#!/bin/bash
# Build "Tool Calls.app" into ./build: the Swift app plus the Omarchy plugin's
# Python scripts (collect.py, discover.py and guard/), which do all the reading and the guard.
# Needs Xcode or Apple's command-line tools (xcode-select --install).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
scripts="$here/../permissions-center-menu"
app="$here/build/Tool Calls.app"

# From the macOS 27 SDK on, SwiftUI's @State is a macro whose compiler plugin comes
# with Xcode but not with the command-line tools. Without it, use a macOS 26 SDK.
tools=$(xcode-select -p)
if [[ -z "${SDKROOT:-}" && "$tools" == */CommandLineTools ]] &&
   [[ ! -e "$tools/usr/lib/swift/host/plugins/libSwiftUIMacros.dylib" ]]; then
  sdk=$(printf '%s\n' "$tools"/SDKs/MacOSX26.*.sdk | sort -V | tail -1)
  if [[ -d "$sdk" ]]; then
    export SDKROOT="$sdk"
    echo "Xcode isn't selected; building with $(basename "$sdk")"
  else
    echo "Warning: no macOS 26 SDK in $tools/SDKs. If the build can't find SwiftUIMacros, install Xcode." >&2
  fi
fi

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
