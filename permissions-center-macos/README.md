# Tool Calls for macOS

The macOS version of the [Omarchy permissions-center-menu plugin](../permissions-center-menu): a
menu-bar app that shows the tool calls Claude Code and Codex made in the last 24 hours, each
agent's permissions, and agent-guard, which blocks, asks about or flags agent access to files you
protect.

The UI is SwiftUI. Everything else is the plugin's own Python scripts, unchanged between the two
versions: `collect.py` reads the agents' local session logs and config files, `discover.py` finds
other agents with [ai-detection-spec](https://github.com/arthur-ai/ai-detection-spec), and
`guard/` writes, installs and enforces the guard's rules. `build.sh` copies them into the app.

## Build and run

You need macOS 13 or later, Xcode or Apple's command-line tools (`xcode-select --install`), and
a `python3` of 3.9 or newer. Apple's command-line tools include one, and so does Homebrew. The
guard's "Draft rule changes" button drafts with Claude Code by default if it's installed, or with
Codex (both need you signed in, but no API key), or with the Anthropic API. The API needs
[uv](https://docs.astral.sh/uv/), to install Anthropic's Python SDK into the guard's private
environment.

```bash
./build.sh
open "build/Tool Calls.app"
```

With only the command-line tools, `build.sh` uses their macOS 26 SDK if it's there: from the
macOS 27 SDK on, SwiftUI needs a compiler plugin that only comes with Xcode. If you have neither
Xcode nor a macOS 26 SDK and the build can't find `SwiftUIMacros`, install Xcode and select it with
`sudo xcode-select -s /Applications/Xcode.app`.

Or, during development, `swift run` in this folder. With only the command-line tools, put
`SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk` in front of it. It reads the scripts straight from
`../permissions-center-menu`. `swift test` needs Xcode, for XCTest. It checks the parsing, and runs `collect.py` and
`apply.py status` once each; they read this Mac's agent logs and change nothing.

The app looks for Python in `/opt/homebrew/bin`, then `/usr/local/bin`, then `~/.local/bin`, then
`/usr/bin`. Set `TOOL_CALLS_PYTHON` to use another one, and `TOOL_CALLS_SCRIPTS` to run the scripts
from another folder.

## What it does, mapped from the Omarchy plugin

| Omarchy plugin | macOS app |
| --- | --- |
| Bar widget: the owl | Menu-bar item: the owl, with the 24-hour count in its tooltip |
| Popup card: the day's total per agent, a bar of its reads, runs, edits and other calls, the three newest guarded actions, and **Open tool calls** / **Govern** | Same, in the menu-bar item's popup; it also has a Quit button. Clicking a guarded action opens it in the window |
| Middle-click the widget to open the window | Use **Open tool calls** in the popup |
| Window sidebar: **Tool calls**, **Activity**, **Swarm**, **Agents** and **Govern**, and the guard's status | Same |
| Agents: one row per harness (Claude Code and Codex, which are governed from the start, and each other agent you govern) with how many instances are running now, its sessions and tool calls in the last 24 hours or 7 days, and its **Last action**. Clicking one opens its page: whether your rules apply to it, with **Stop governing**, which is also on its row (Claude Code and Codex keep their rows, and **Govern** puts them back), its instances (running, or all in that time), and a live table of its tool calls. Picking an instance, in the list or the filter, shows more about it and keeps only its calls | Same |
| **Discover agents**, on the Agents page: scans the machine for other AI agents with [ai-detection-spec](https://github.com/arthur-ai/ai-detection-spec) (75 known ones), only when clicked, and lists each with its version, whether it's running or installed, and what gave it away. The last result is kept. **Govern** on a row puts the guard's hook in that agent's own settings, so your rules apply to it too, and moves the agent up into the main table; its page there shows any step left to do in the agent and **Stop governing**. Agents that already run Claude Code's hooks need nothing, and the ones the guard has no way into say **Can't govern yet**. Deckard doesn't read these agents' own logs: the hook notes each call as it checks it (the tool, its command or path, the folder and the session, never file contents) in `~/.local/state/agent-guard/calls.jsonl`, about the last 6 MB. So their calls show from when you govern them, while the guard is on, and as allowed or blocked rather than done or failed. Needs [osquery](https://osquery.io) (`sudo pacman -S osquery`); the first scan downloads the spec's pinned release from GitHub | Same; install osquery with `brew install --cask osquery` |
| Tool calls, the page the window opens on: every tool call as it happens, newest first, refreshed every 2 seconds while it shows (time, agent, tool, the command or path, project, and the guard's outcome or whether it ran, failed or is still running), filtered by agent or to guarded calls, with **Pause**. A new row flashes; clicking a guarded row opens its detail, any other row shows all of it | Same |
| Activity: per-agent and guarded totals, actions per hour (stacked per agent, guarded calls red at the top), each agent's most used tools (red at the end for caught calls), the guarded actions, and each agent's permission settings, for the last 24 hours or 7 days | Same; **Show all rules and projects** reveals every rule and project setting |
| Swarm: the sessions open now, and the agents they started that are still going, as a graph, refreshed every 3 seconds. A session you close, or a subagent that finishes or is stopped, leaves on the next refresh. The time range (15 minutes to 24 hours) sets how far back messages go. A line joins a session to the subagents it started (Claude Code's Agent tool, Codex subagent threads) and to runs of the other agent (`codex exec`, `claude -p`); each new message sends a dot along it, from sender to receiver. Sessions that talked to no other agent sit in a row at the bottom. A side panel sums it up, or shows the clicked agent's details and messages | Same |
| Guarded action detail: what happened, the matched rule, the session, the tool call's input and the calls around it, and **Open session log** | Same; the log opens in the app macOS has for `.jsonl` files |
| Govern: describe a change, review the drafted ADD / CHANGE / REMOVE rows (change a row's action, keep a rule it would remove), apply or discard; the active rules with their hits in the last 24 hours; **Pre-made policies** (media, keys and secrets, documents, downloads, browser data, passwords, chats and mail, shell setup), cards that put a set of rules in the review with one click and can take them out again; drafting with the Anthropic API, Claude Code or Codex | Same |
| Refresh every 5 minutes, on opening the popup, and every minute while the window is open | Same |
| `R` refreshes, `Esc` or `Q` closes the window | `⌘R` refreshes, `Esc` or `⌘W` closes the window, `⌘Q` quits |
| `Ctrl+Enter` sends a description to Claude | `⌘↩` |
| Follows the Omarchy language (English only shipped) | English |
| Guard notifications through `omarchy-notification-send`; clicking one opens that action in the window | macOS notifications through `osascript`, which show Script Editor's icon rather than the owl and can't open the window when clicked |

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
3. Clicking it opens the popup: "Last 24 hours", a card per agent whose kind-of-action bar and
   counts add up to its total, "Guard on" or "Guard off", and up to three guarded actions from the
   last day. The **Updated** time moves forward each time you open it.
4. **Open tool calls** opens the window in front on Tool calls, **Govern** on that
   page, and a guarded action in the popup on its detail. `⌘R` refreshes, `Esc` and `⌘W` close it.
5. Tool calls: running Claude Code or Codex adds a row within about 2 seconds, which flashes;
   **Running** turns into **Done** or **Failed**. **Pause** stops it, the agent menu and **Guarded**
   filter it, a click shows a long command whole, and a guarded row opens its detail, whose Back
   returns to Tool calls.
6. Activity: the per-hour chart and most-used tools match the Claude Code and Codex use of the last
   day. **7 days** switches to 28 six-hour columns labelled by weekday, and back.
7. Permission settings list your `~/.claude/settings.json` and `~/.codex/config.toml` mode,
   sandbox and user allow rules. **Show all rules and projects** shows Codex's trusted projects,
   even on Python 3.9.
8. Without osquery, **Discover agents** on Agents says how to install it. With it, the scan finishes in about ten seconds and lists the agents this Mac has. Clicking
   one shows the paths it was found at. The result is still there after reopening the app.
9. Guard, start to finish:
   - With no choice saved, **Draft rules with** starts on Claude Code if it's installed. Draft a
     change with it (and with Codex, if installed), and discard each.
   - Switch to Anthropic API. **Set up** installs the SDK (needs uv), and the description box
     becomes usable. Paste an API key into the key field with `⌘V`, and save it.
   - Describe something, for example "flag anything that reads ~/guard-test.txt", and send it
     with `⌘↩`. A review card appears with an ADD row. Switch its action to Block and back to Flag,
     then **Apply** it.
   - The sidebar says "Guard on · 1 rule", and `~/.claude/settings.json` has a `PreToolUse` hook
     that starts with an absolute Python path.
   - In a new Claude Code session, have it `cat ~/guard-test.txt`. A macOS notification says
     "Flagged: Claude Code". After `⌘R`, the popup lists it under Guarded today, the Claude Code
     card shows "1 guarded", the newest chart column and the Bash bar show red, and the rule's
     hits go up on Govern.
   - Click the action in the popup or the Guarded actions table. The detail page shows the
     sentence, the matched rule, the session, the tool call and the calls around it, and
     **Open session log** opens the log.
   - Describe a change that removes the rule. The review card shows a REMOVE row; **Keep this rule**
     drops it from the proposal. **Discard** drops the proposal.
   - **Turn off** removes the hook from both agents' settings and dims the rules, and the × next to
     the rule removes it.
