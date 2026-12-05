#!/usr/bin/env bash
# UNTESTED: written on Linux, never run on a Mac.
#
# Build Deckard.app and Deckard-<version>.dmg into packaging/out/:
#   Deckard.app/Contents/MacOS/deckard
#   Deckard.app/Contents/Resources/{osquery/osqueryi, ai-detection-spec}   (`<exe>/../Resources`)
#
# Run `./fetch-osquery.sh macos` first. Signing and notarization run only when
# DECKARD_SIGN_IDENTITY (a "Developer ID Application: ..." identity) is set; notarizing
# also needs DECKARD_NOTARY_PROFILE (a `xcrun notarytool store-credentials` profile).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
out="$here/out"
target="${CARGO_TARGET_DIR:-$root/target}"

[ -x "$here/resources/osquery/osqueryi" ] || { echo "no osqueryi: run $here/fetch-osquery.sh macos" >&2; exit 1; }
(cd "$here/resources/ai-detection-spec" && shasum -a 256 -c --quiet SHA256SUMS)

# One binary for both architectures.
(cd "$root" && cargo build --release --locked -p deckard --target aarch64-apple-darwin \
  && cargo build --release --locked -p deckard --target x86_64-apple-darwin)
app="$out/Deckard.app"
rm -rf "$app" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/osquery"
lipo -create -output "$app/Contents/MacOS/deckard" \
  "$target/aarch64-apple-darwin/release/deckard" "$target/x86_64-apple-darwin/release/deckard"
strip -x "$app/Contents/MacOS/deckard"
version="$("$app/Contents/MacOS/deckard" --version | cut -d' ' -f2)"
sed "s/@VERSION@/$version/g" "$here/macos/Info.plist" > "$app/Contents/Info.plist"

install -m755 "$here/resources/osquery/osqueryi" "$app/Contents/Resources/osquery/osqueryi"
install -m644 "$here/resources/osquery/LICENSE" "$here/resources/osquery/LICENSE-Apache-2.0" "$app/Contents/Resources/osquery/"
cp -a "$here/resources/ai-detection-spec" "$app/Contents/Resources/ai-detection-spec"

# Icon: the owl, at the sizes an .icns wants.
iconset="$out/Deckard.iconset" && rm -rf "$iconset" && mkdir -p "$iconset"
for s in 16 32 128 256 512; do
  rsvg-convert -w $s -h $s --keep-aspect-ratio "$here/linux/ai.arthur.deckard.svg" -o "$iconset/icon_${s}x${s}.png"
  rsvg-convert -w $((s*2)) -h $((s*2)) --keep-aspect-ratio "$here/linux/ai.arthur.deckard.svg" -o "$iconset/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Deckard.icns" && rm -rf "$iconset"

if [ -n "${DECKARD_SIGN_IDENTITY:-}" ]; then
  # Inside out: the bundled runner first, then the app.
  codesign --force --options runtime --timestamp -s "$DECKARD_SIGN_IDENTITY" "$app/Contents/Resources/osquery/osqueryi"
  codesign --force --options runtime --timestamp --entitlements "$here/macos/entitlements.plist" \
    -s "$DECKARD_SIGN_IDENTITY" "$app"
fi

dmg="$out/Deckard-$version.dmg"
rm -f "$dmg"
staging="$out/dmg" && rm -rf "$staging" && mkdir -p "$staging"
cp -a "$app" "$staging/" && ln -s /Applications "$staging/Applications"
hdiutil create -volname Deckard -srcfolder "$staging" -ov -format UDZO "$dmg"
rm -rf "$staging"
if [ -n "${DECKARD_SIGN_IDENTITY:-}" ]; then
  codesign --force --timestamp -s "$DECKARD_SIGN_IDENTITY" "$dmg"
  if [ -n "${DECKARD_NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$dmg" --keychain-profile "$DECKARD_NOTARY_PROFILE" --wait
    xcrun stapler staple "$dmg"
  fi
fi
ls -l "$dmg"
