#!/usr/bin/env bash
# Fetch osquery 5.24.1 for Linux x86_64 from osquery's GitHub release, check it against the
# digest GitHub publishes for the asset, and put the stripped binary at
# bundle/osquery/osqueryi. The .deb's binary is the stripped one; the tarball's is not.
set -euo pipefail
cd "$(dirname "$0")"
VERSION=5.24.1
ASSET="osquery_${VERSION}-1.linux_amd64.deb"
SHA256=c6a37aec1156712cce0fafeb01a3697a2b73a1863a2b39fc3473b07600aea68d
mkdir -p download bundle/osquery
[ -f "download/$ASSET" ] || curl -fsSL -o "download/$ASSET" \
  "https://github.com/osquery/osquery/releases/download/$VERSION/$ASSET"
echo "$SHA256  download/$ASSET" | sha256sum -c --quiet
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
( cd "$work" && bsdtar -xf "$OLDPWD/download/$ASSET" data.tar.gz && tar -xzf data.tar.gz ./opt/osquery/bin/osqueryd )
install -m 755 "$work/opt/osquery/bin/osqueryd" bundle/osquery/osqueryi
for f in LICENSE LICENSE-Apache-2.0; do
  [ -f "bundle/osquery/$f" ] || curl -fsSL -o "bundle/osquery/$f" \
    "https://raw.githubusercontent.com/osquery/osquery/$VERSION/$f"
done
bundle/osquery/osqueryi --version
