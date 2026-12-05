#!/usr/bin/env bash
# Build Deckard's Linux packages into packaging/out/:
#   deckard_<version>_amd64.deb   and   Deckard-<version>-x86_64.AppImage
#
# Both carry the same tree: usr/bin/deckard and usr/lib/deckard/{osquery,ai-detection-spec},
# which is where the scanner looks (`<exe>/../lib/deckard`).
#
# The binary is compiled in a Debian bookworm container (podman or docker), so it needs only
# glibc 2.36 and runs on Debian 12+, Ubuntu 23.04+ and anything newer; `--host` compiles with
# this machine's toolchain instead (the result then needs this machine's glibc or newer).
#
# Needs: podman or docker (or cargo with --host), strip, ar, tar, xz, rsvg-convert.
# Run ./fetch-osquery.sh first.
# No root: the .deb is assembled with ar/tar (dpkg-deb isn't required), and appimagetool
# runs with --appimage-extract-and-run, so FUSE isn't needed either.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
out="$here/out"
dl="$here/download"
target="${CARGO_TARGET_DIR:-$root/target}"
arch=amd64
appimage_arch=x86_64

# appimagetool and its runtime, pinned to what was first downloaded (trust on first use).
APPIMAGETOOL_URL=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
APPIMAGETOOL_SHA256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

fetch() { # url file sha256
  local url=$1 file=$2 sum=$3
  if [ ! -f "$file" ]; then curl -fsSL -o "$file.part" "$url" && mv "$file.part" "$file"; fi
  echo "$sum  $file" | sha256sum -c --quiet - || { echo "checksum mismatch: $file" >&2; rm -f "$file"; exit 1; }
}

[ -x "$here/resources/osquery/osqueryi" ] || { echo "no osqueryi: run $here/fetch-osquery.sh first" >&2; exit 1; }
(cd "$here/resources/ai-detection-spec" && sha256sum -c --quiet SHA256SUMS)

# ---- binary. The workspace has no release profile yet, so strip here.
if [ "${1:-}" = "--host" ]; then
  (cd "$root" && cargo build --release --locked -p deckard)
  binary="$target/release/deckard"
else
  engine="$(command -v podman || command -v docker)" || { echo "needs podman or docker (or --host)" >&2; exit 1; }
  # The toolchain comes from rust-toolchain.toml; crates and build output persist between runs.
  ctarget="$target/bookworm"
  mkdir -p "$ctarget/cargo-home"
  "$engine" run --rm --name deckard-build -v "$root:/src:Z" -v "$ctarget:/build:Z" \
    -e CARGO_HOME=/build/cargo-home -e RUSTUP_HOME=/build/rustup -e CARGO_TARGET_DIR=/build/target \
    -w /src docker.io/library/debian:bookworm sh -euc '
      export PATH=/build/cargo-home/bin:$PATH DEBIAN_FRONTEND=noninteractive
      apt-get update -qq && apt-get install -y -qq --no-install-recommends \
        ca-certificates curl gcc g++ make pkg-config libc6-dev \
        libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev >/dev/null
      command -v rustup >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain none
      cargo build --release --locked -p deckard'
  binary="$ctarget/target/release/deckard"
fi
rm -rf "$out/stage" && mkdir -p "$out/stage"
stage="$out/stage/tree"
install -Dm755 "$binary" "$stage/usr/bin/deckard"
strip --strip-all "$stage/usr/bin/deckard"
version="$("$stage/usr/bin/deckard" --version | cut -d' ' -f2)"
echo "== deckard $version"

# ---- the bundle the scanner needs.
lib="$stage/usr/lib/deckard"
mkdir -p "$lib/osquery"
install -m755 "$here/resources/osquery/osqueryi" "$lib/osquery/osqueryi"
install -m644 "$here/resources/osquery/LICENSE" "$here/resources/osquery/LICENSE-Apache-2.0" "$lib/osquery/"
cp -a "$here/resources/ai-detection-spec" "$lib/ai-detection-spec"

# ---- desktop integration.
install -Dm644 "$here/linux/ai.arthur.deckard.desktop" "$stage/usr/share/applications/ai.arthur.deckard.desktop"
install -Dm644 "$here/linux/ai.arthur.deckard.svg" "$stage/usr/share/icons/hicolor/scalable/apps/ai.arthur.deckard.svg"
for s in 64 128 256; do
  mkdir -p "$stage/usr/share/icons/hicolor/${s}x${s}/apps"
  rsvg-convert -w "$s" -h "$s" --keep-aspect-ratio "$here/linux/ai.arthur.deckard.svg" \
    -o "$stage/usr/share/icons/hicolor/${s}x${s}/apps/ai.arthur.deckard.png"
done
install -Dm644 "$root/../LICENSE" "$stage/usr/share/doc/deckard/copyright"

# ---- .deb, by hand: debian-binary, control.tar.xz, data.tar.xz.
deb="$out/deckard_${version}_${arch}.deb"
work="$out/stage/deb" && mkdir -p "$work/control"
size_kb="$(du -sk "$stage" | cut -f1)"
# Libraries the binary links (ldd) or loads at run time (dlopen: Wayland, EGL, Vulkan).
cat > "$work/control/control" <<CONTROL
Package: deckard
Version: $version
Architecture: $arch
Maintainer: Arthur <engineering@arthur.ai>
Installed-Size: $size_kb
Depends: libc6 (>= 2.36), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libxau6, libxdmcp6, libwayland-client0, libwayland-egl1, libegl1, libvulkan1
Recommends: mesa-vulkan-drivers, fonts-dejavu-core
Section: admin
Priority: optional
Homepage: https://github.com/arthur-ai/deckard
Description: Find the AI agents on this computer
 Deckard lists the AI agents installed on this machine (coding agents, personal
 agents, AI browsers and extensions, MCP servers) from a local scan. It reads
 what is installed, changes nothing, and sends nothing anywhere. Bundles osquery.
CONTROL
(cd "$stage" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$work/control/md5sums"
echo "2.0" > "$work/debian-binary"
tar --owner=0 --group=0 --numeric-owner -C "$work/control" -cJf "$work/control.tar.xz" .
tar --owner=0 --group=0 --numeric-owner -C "$stage" -cJf "$work/data.tar.xz" ./usr
rm -f "$deb"
(cd "$work" && ar rc "$deb" debian-binary control.tar.xz data.tar.xz)

# ---- AppImage: the same tree as an AppDir.
appdir="$out/stage/Deckard.AppDir"
cp -a "$stage" "$appdir"
install -m755 "$here/linux/AppRun" "$appdir/AppRun"
cp "$here/linux/ai.arthur.deckard.desktop" "$appdir/"
cp "$stage/usr/share/icons/hicolor/256x256/apps/ai.arthur.deckard.png" "$appdir/ai.arthur.deckard.png"
mkdir -p "$dl"
fetch "$APPIMAGETOOL_URL" "$dl/appimagetool-1.9.1-x86_64.AppImage" "$APPIMAGETOOL_SHA256"
fetch "$RUNTIME_URL" "$dl/runtime-x86_64-20251108" "$RUNTIME_SHA256"
chmod +x "$dl/appimagetool-1.9.1-x86_64.AppImage"
appimage="$out/Deckard-${version}-${appimage_arch}.AppImage"
ARCH=$appimage_arch "$dl/appimagetool-1.9.1-x86_64.AppImage" --appimage-extract-and-run \
  --no-appstream --runtime-file "$dl/runtime-x86_64-20251108" "$appdir" "$appimage" >"$out/stage/appimagetool.log" 2>&1 \
  || { cat "$out/stage/appimagetool.log" >&2; exit 1; }

rm -rf "$out/stage"
echo "== built"
ls -l "$deb" "$appimage"
