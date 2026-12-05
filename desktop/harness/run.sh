#!/usr/bin/env bash
# The differential test, in one command: unit and conformance tests for the engine
# path, then the harness: the engine image and deckard-headless on the same config,
# against the same fake AWS and the same local folders, their events diffed.
#
#   harness/run.sh [--live] [--image arthurplatform/deckard:0.2.3] [--only engine|port]
#
# --live adds a scan of this machine (see src/main.rs); its results stay in out/live/.
# Needs Docker and the Rust toolchain. Exits 1 on any difference; see harness/out/.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
cargo test --quiet -p deckard-core -p deckard-classify -p deckard-connectors
cargo build --release --quiet -p deckard-headless -p deckard-harness
exec "$CARGO_TARGET_DIR/release/deckard-harness" "$@"
