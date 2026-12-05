#!/usr/bin/env bash
# Lay the scanner out as an installed Linux package would:
#   stage/bin/scanner
#   stage/lib/deckard/osquery/osqueryi
#   stage/lib/deckard/ai-detection-spec/{bin,dist,VERSION,SHA256SUMS}
set -euo pipefail
cd "$(dirname "$0")"
[ -x bundle/osquery/osqueryi ] || ./fetch-osquery.sh
( cd bundle/ai-detection-spec && sha256sum -c --quiet SHA256SUMS )
cargo build --release -q
rm -rf stage
mkdir -p stage/bin stage/lib/deckard
install -m 755 target/release/scanner stage/bin/scanner
cp -a bundle/osquery bundle/ai-detection-spec stage/lib/deckard/
du -sh stage/bin/scanner stage/lib/deckard/* stage
