#!/bin/bash
# Build "Tool Calls.app" into ./build: the Swift app plus the Omarchy plugin's
# Python scripts (collect.py, discover.py and guard/), which do all the reading and the guard.
# Needs Xcode or Apple's command-line tools (xcode-select --install).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
scripts="$here/../permissions-center-menu"
app="$here/build/Tool Calls.app"

swift build -c release --package-path "$here"
bin=$(swift build -c release --package-path "$here" --show-bin-path)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/scripts/guard"
cp "$bin/ToolCalls" "$app/Contents/MacOS/ToolCalls"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$scripts/collect.py" "$scripts/discover.py" "$app/Contents/Resources/scripts/"
cp "$scripts/guard/apply.py" "$scripts/guard/agents.json" "$scripts/guard/hook.py" "$scripts/guard/translate.py" "$app/Contents/Resources/scripts/guard/"
cp -R "$scripts/guard/plugins" "$app/Contents/Resources/scripts/guard/"

# Ad-hoc signature, enough to run it on this Mac.
codesign --force --sign - "$app"
echo "Built $app"
