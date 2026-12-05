#!/usr/bin/env bash
# The differential test, in one command: build the harness and the port, then run the
# engine image and the port against the same fake AWS and diff what each sent.
#
#   ./run.sh [--image arthurplatform/deckard:0.2.3] [--only engine|port]
#
# Needs Docker and a Rust toolchain. Exits 1 on any difference; see out/.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --quiet --workspace
exec target/release/harness "$@"
