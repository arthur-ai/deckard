#!/usr/bin/env bash
# Fetch osquery 5.24.1 from osquery's GitHub release, check it against the SHA-256 GitHub
# publishes for the asset, and install the binary as resources/osquery/osqueryi, where the
# scanner and the packages look for it. osquery picks shell mode from the name it runs as.
#
# Usage: packaging/fetch-osquery.sh [linux-x86_64|linux-aarch64|macos]   (default: this machine)
#
# linux-x86_64 takes the .deb's binary, which is stripped (86.5 MB; the tarball's is 292 MB
# with debug info). linux-aarch64 strips the tarball's. macos takes the universal bare
# binary (44.6 MB) and is untested.
set -euo pipefail
cd "$(dirname "$0")"
VERSION=5.24.1

target="${1:-}"
if [ -z "$target" ]; then
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=linux-x86_64 ;;
    Linux-aarch64|Linux-arm64) target=linux-aarch64 ;;
    Darwin-*) target=macos ;;
    *) echo "fetch-osquery: no osquery build for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
  esac
fi

case "$target" in
  linux-x86_64)
    asset="osquery_${VERSION}-1.linux_amd64.deb"
    sha=c6a37aec1156712cce0fafeb01a3697a2b73a1863a2b39fc3473b07600aea68d ;;
  linux-aarch64)
    asset="osquery-${VERSION}_1.linux_aarch64.tar.gz"
    sha=121246c1c0f798dde5218d308f56e112d44f2b81fb28d215ebc5ed932a8c9bed ;;
  macos)
    asset="osqueryd-macos-bare-${VERSION}.tar.gz"
    sha=33b5ef57e24bb4af048ace9254562fdf125d396c77d3ccbfdca66ed99be1e903 ;;
  *) echo "fetch-osquery: unknown target $target" >&2; exit 2 ;;
esac

mkdir -p download resources/osquery
[ -f "download/$asset" ] || curl -fsSL -o "download/$asset" \
  "https://github.com/osquery/osquery/releases/download/$VERSION/$asset"
# macOS's sha256sum is BSD's, without --quiet; its shasum (Perl) takes it.
if [ "$(uname -s)" = Darwin ]; then sha256check() { shasum -a 256 -c --quiet; }; else sha256check() { sha256sum -c --quiet; }; fi
echo "$sha  download/$asset" | sha256check

work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
case "$target" in
  linux-x86_64)
    (cd "$work" && bsdtar -xf "$OLDPWD/download/$asset" data.tar.gz && tar -xzf data.tar.gz ./opt/osquery/bin/osqueryd)
    bin="$work/opt/osquery/bin/osqueryd" ;;
  linux-aarch64)
    tar -xzf "download/$asset" -C "$work" ./opt/osquery/bin/osqueryd
    bin="$work/opt/osquery/bin/osqueryd"
    strip "$bin" ;;
  macos)
    tar -xzf "download/$asset" -C "$work"
    bin="$(find "$work" -type f -name osqueryd | head -1)" ;;
esac
install -m 755 "$bin" resources/osquery/osqueryi
echo "resources/osquery/osqueryi: $(du -h resources/osquery/osqueryi | cut -f1) ($target, osquery $VERSION)"
