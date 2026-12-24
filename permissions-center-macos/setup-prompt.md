Install and set up Deckard for macOS on this Mac, end to end. Deckard is a menu-bar app that shows the tool calls Claude Code and Codex make, and can guard files from them. It's built from source: https://github.com/arthur-ai/deckard, branch thomas-permissions-center, folder permissions-center-macos.

This Mac may be brand new or already have everything. Check each requirement first, install only what's missing, and make every step safe to run again.

## Rules

- You can't type my password. Never run sudo yourself. When a step needs a password or a click, tell me exactly what to do, wait until I say it's done, then check it yourself.
- Don't install Homebrew, or upgrade or remove anything I already have.
- Don't delete or overwrite local changes in an existing checkout.
- Don't turn on Deckard's guard, add rules, or edit ~/.claude or ~/.codex settings. I'll do that in the app.
- If a step fails, read the error and fix the cause. If you can't, stop and show me the error.
- Give me one line after each step.

## 1. Check the Mac

Run `sw_vers -productVersion`. Deckard needs macOS 13 or later; if it's older, stop.

## 2. Apple's developer tools (these provide git, Swift and python3)

- Run `xcode-select -p` before using git, swift or python3, which are only stubs on a new Mac.
- If it fails, run `xcode-select --install`, and tell me to click Install in the window that opens and say when it's finished.
- Check that `git --version` and `swift --version` work, and that Swift is 5.9 or later. If Swift is older, have me update the tools in System Settings > General > Software Update.
- If you see an Xcode license error, have me run `sudo xcodebuild -license accept` in Terminal.

## 3. Python 3.9 or later

Deckard uses the first of these that exists: /opt/homebrew/bin/python3, /usr/local/bin/python3, ~/.local/bin/python3, /usr/bin/python3. Run that one with `--version`. If it's older than 3.9, stop and ask me how I want to update it.

## 4. osquery (used by "Discover agents")

- It's installed if `command -v osqueryi` finds it, or if /usr/local/bin/osqueryi or /opt/osquery/lib/osquery.app/Contents/MacOS/osqueryi exists.
- If it's missing, get the .pkg URL from https://api.github.com/repos/osquery/osquery/releases/latest and download it to a new temporary folder.
- Run `pkgutil --check-signature` on it. Continue only if it's signed with a Developer ID Installer certificate belonging to osquery, and notarized.
- `open` the .pkg, tell me to click through the installer and enter my password, and wait. Then check again.
- If I'd rather skip it, carry on: only "Discover agents" needs it.

## 5. Get the code

- Use ~/deckard. If it doesn't exist: `git clone --branch thomas-permissions-center https://github.com/arthur-ai/deckard.git ~/deckard`
- If that branch no longer exists, it has probably been merged: clone main, and check that it has permissions-center-macos. If it doesn't, stop.
- If ~/deckard is already a checkout of arthur-ai/deckard, with no local changes and on the right branch, run `git pull --ff-only`. If it has local changes, is on another branch, or is something else, leave it alone and clone to ~/deckard-macos instead.

## 6. Build

- In the checkout, run `./permissions-center-macos/build.sh` with a 10-minute timeout. Warnings are fine. It must end with "Built .../build/Deckard.app".
- If it can't find SwiftUIMacros, this Mac needs full Xcode. Have me install it from the App Store, open it once, and run `sudo xcode-select -s /Applications/Xcode.app` in Terminal. Then build again.

## 7. Install and open

- If /Applications/Deckard.app exists, check that its CFBundleIdentifier is ai.arthur.deckard.tool-calls. If it isn't, stop and ask me.
- If Deckard is running, quit it with `pkill -x Deckard`.
- Replace /Applications/Deckard.app with the new build, using `ditto`. If /Applications isn't writable, use ~/Applications.
- `open` the installed app.

## 8. Verify

- `pgrep -x Deckard` finds it running.
- `codesign --verify --deep --strict` passes on the installed app.
- With the Python from step 3, run these from the installed app's Contents/Resources/scripts folder. Each must print JSON with no "error". They only read, so just tell me whether they passed, not what's in my logs:
  - `<python> -I collect.py`
  - `<python> -I guard/apply.py status`

## 9. Finish

Tell me what was already there, what you installed, what was skipped, and where the app and the code are. Then tell me:

- Deckard is the owl in the menu bar and has no Dock icon. If I can't see it, the menu bar may be full. Click it, then "Open tool calls".
- The lists stay empty until I've used Claude Code or Codex in the last 24 hours.
- To protect files, open Govern, and pick a pre-made policy or describe a rule. Nothing is guarded until I apply one.
- To find other AI agents, use Agents > Discover agents.
- To open it at login, add it in System Settings > General > Login Items.
- To update it, run this prompt again.
