# Tool Calls for macOS

The macOS version of the [Omarchy permissions-center-menu plugin](../permissions-center-menu): a
menu-bar app that shows the tool calls Claude Code and Codex made in the last 24 hours, each
agent's permissions, and agent-guard, which blocks, asks about or flags agent access to files you
protect.

The UI is SwiftUI. Everything else is the plugin's own Python scripts, unchanged between the two
versions: `collect.py` reads the agents' local session logs and config files, and `guard/`
writes, installs and enforces the guard's rules. `build.sh` copies them into the app.

## Build and run

You need macOS 13 or later, Xcode or Apple's command-line tools (`xcode-select --install`), and
a `python3` of 3.9 or newer. Apple's command-line tools include one, and so does Homebrew. For
the guard's "Write rules" button you also need [uv](https://docs.astral.sh/uv/), to install
Anthropic's Python SDK into the guard's private environment.

```bash
./build.sh
open "build/Tool Calls.app"
```

Or, during development, `swift run` in this folder. It reads the scripts straight from
`../permissions-center-menu`. `swift test` checks the parsing, and runs `collect.py` and
`apply.py status` once each; they read this Mac's agent logs and change nothing.

The app looks for Python in `/opt/homebrew/bin`, then `/usr/local/bin`, then `~/.local/bin`, then
`/usr/bin`. Set `TOOL_CALLS_PYTHON` to use another one, and `TOOL_CALLS_SCRIPTS` to run the scripts
from another folder.

## What it does, mapped from the Omarchy plugin

| Omarchy plugin | macOS app |
| --- | --- |
| Bar widget with the 24-hour count | Menu-bar item with the count |
| Popup card: a bar per agent, red at the end for calls the guard caught | Same, in the menu-bar item's popup; it also has a Quit button |
| Middle-click the widget to open the window | Use **Open window** in the popup |
| Window: guard panel, then per agent the hourly columns (red at the top for caught calls), tool bars (red at the end), guard activity and permissions | Same |
| Refresh every 5 minutes, on opening the popup, and every minute while the window is open | Same |
| `R` refreshes, `Esc` or `Q` closes the window | `⌘R` refreshes, `Esc` or `⌘W` closes the window, `⌘Q` quits |
| `Ctrl+Enter` sends a description to Claude | `⌘↩` |
| Follows the Omarchy language (English only shipped) | English |
| Guard notifications through `omarchy-notification-send` | macOS notifications through `osascript`, which show Script Editor's icon rather than the owl |

The guard also keeps working without the app open: its hook runs from
`~/.local/share/agent-guard/hook.py`, and its config, log and API key stay in
`~/.config/agent-guard` and `~/.local/state/agent-guard`, as they do on Linux. On macOS the
hook is registered with the absolute path of the Python that installed it, because an agent
opened from the Dock gets a bare `PATH`. If you move the app or change Python, apply the rules
again (turn the guard off and on).

## Testing checklist

Written while the app had only been built on Linux, where the Swift couldn't be compiled. Check:

1. `./build.sh` builds, and `swift test` passes.
2. The app shows a menu-bar item (an owl, with the count in its tooltip) and no Dock icon.
3. Clicking it opens the popup, with a bar per agent and an **Updated** time that moves forward
   each time you open it.
4. **Open window** opens the window in front. `⌘R` refreshes it, `Esc` and `⌘W` close it.
5. The hourly columns and tool bars match the Claude Code and Codex use of the last day.
6. The Permissions sections list your `~/.claude/settings.json` and `~/.codex/config.toml`
   settings. Codex's should show its approval, sandbox and trusted projects, even on Python 3.9.
7. Guard, start to finish:
   - **Set up** installs the SDK (needs uv), and the description box becomes usable.
   - Paste an API key into the key field with `⌘V`, and save it.
   - Describe something, for example "flag anything that reads ~/guard-test.txt", and send it
     with `⌘↩`. A proposal appears. **Apply** it.
   - The header says "On · 1 rule · hooked into Claude Code, Codex", and
     `~/.claude/settings.json` has a `PreToolUse` hook that starts with an absolute Python path.
   - In a new Claude Code session, have it `cat ~/guard-test.txt`. A macOS notification says
     "Flagged: Claude Code". After `⌘R`, the Claude Code bar in the popup, the newest hourly
     column and the Bash row show red.
   - **Turn off** removes the hook from both agents' settings, and the × next to the rule removes it.
