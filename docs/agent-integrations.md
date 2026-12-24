# Watching and guarding other agents

For each agent that [ai-detection-spec](https://github.com/arthur-ai/ai-detection-spec) v0.20.1 can find, this says how Deckard could **watch** it (list its tool calls) and **guard** it (check a call before it runs, and block it or ask first). It is the groundwork for registering agents that "Discover agents" finds.

Researched on 21 December 2026 from official docs and source code. **No agent was run.** Before building an integration, test it against the real agent. The same data, keyed by catalog id, is in [agent-integrations.json](agent-integrations.json).

## What this turned up in Deckard

1. **"Ask" rules did not stop Codex** (fixed). Codex 0.179.0 rejects a hook's "ask" reply and runs the call; its own test for this is named `unsupported_permission_decision_fails_open`. Deckard now blocks instead when an agent can't ask.
2. **Edits under unknown tool names got past edit-only rules** (fixed). `hook.py` only knew a few names for an edit, so it missed `search_replace` (Grok), `replace`, `write`, `patch` and `StrReplace`. It now goes by the words in the name.
3. **Agents name the parts of a call differently.** Antigravity, for one, sends `toolCall.name` and `toolCall.args`. `guard/agents.json` describes this per agent.
4. **The hook in Claude Code's settings used the matcher `*`** (fixed). Devin reads the same file and treats the matcher as a regular expression, where `*` isn't valid. It is now empty, which matches everything in both.

## What Deckard can govern now

`guard/agents.json` lists 42 agents besides Claude Code and Codex: 34 that **Govern** on the Agents page puts a hook or plugin into, and 8 that already run the hooks in Claude Code's or Codex's settings (some only in part). Everything else shows "Can't govern yet".

A governed agent gets a row in the main Agents table. Its sessions and tool calls come from the hook, which notes each call it checks, not from the agent's own logs listed below. A session counts as running while the process that ran the hook is alive.

This was tested by installing and removing each one in a throwaway home folder and sending the hook the messages each agent's docs or source describe. **None of it has run inside the real agents.** The least certain are Muse Code, Trae, Devin, Amp, Maki and Octomind, whose formats come from docs or other people's code, or whose plugins were only checked for syntax.

Left out on purpose:

- **Kiro IDE**: its docs credit the shared hooks folder to the Kiro CLI only.
- **Open WebUI**: only an admin's server setting comes close, and it can ask but never block.
- **Pinvou Agent**: its hook list is built into the app.

## What registering an agent needs

- **Its own `--agent` name**, a map from its tool names to read, edit and run, and a reader for its message shape.
- **Its own reply format.** Exit 2 blocks in most agents, but in Mistral Vibe and Antigravity a non-zero exit counts as a failed hook and the call runs. They need `{"decision":"deny"}` with exit 0.
- **A rule for "ask" where the agent can't ask.** Blocking with a clear reason is the safe choice.
- **Failure settings.** Most agents run the call if the hook crashes or times out. Turn on the agent's "block on failure" setting where there is one.
- **The user's approval inside the agent.** Several skip a new hook until the user trusts it (Codex, Grok, Hermes). Deckard should show "installed, not yet approved" rather than "guarded".
- **A check for double runs.** Agents that also load Claude Code's hooks could run Deckard twice.

## Recommended order

1. **Grok and Hermes.** Both were found on the development machine. Grok already loads Deckard's Claude hook once the folder is trusted. Hermes 0.21.1, the version there, can block but not ask from a command hook; 0.22.0 and later can do both.
2. **Pi**, also found there. It needs a small extension, which then serves as the model for the other plugin agents (Oh My Pi is a fork, but has its own folders).
3. **Cursor (Grok Build), Devin Desktop and Devin CLI**, where Deckard's hook may already be running under the wrong name.
4. **Qwen Code, Copilot CLI, Junie, Gemini CLI and Antigravity**: hooks that can ask, and local session files. Whether Antigravity's session files hold full tool arguments is not confirmed.
5. **opencode, then Kilo Code**, which is built on it.
6. The rest of the hook groups as people ask for them. For everything in the last group, show the agent as found and say that it can't be watched or guarded.


## Already covered, at least in part

These use Claude Code's or Codex's own settings and session files, so part of what they do already reaches Deckard. The rest of each product does not.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Claude Code](#claude-code) | `claude-code` | full | full | source code |
| [Codex CLI](#codex-cli) | `codex-cli` | full | full | source code |
| [Claude Desktop](#claude-desktop) | `claude-desktop` | partial | partial | official docs |
| [ChatGPT desktop app (with Codex)](#chatgpt-desktop) | `chatgpt-desktop` | partial | partial | official docs |
| [Claude in Chrome (extension)](#claude-in-chrome) | `claude-in-chrome` | partial | partial | official docs |

## Deckard's Claude hook may already run here

They load the hooks in `~/.claude/settings.json` by default. Deckard would log their calls as Claude Code, and would miss edits whose tool names it does not know. They need their own name, tool names and session reader. Craft Agents is inferred from its SDK, not documented.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Grok Build (xAI)](#grok) | `grok` | full | full | official docs |
| [Cursor (Grok Build desktop app)](#cursor) | `cursor` | full | full | official docs |
| [Devin Desktop (formerly Windsurf)](#windsurf) | `windsurf` | full | partial | official docs |
| [Devin CLI (Cognition)](#devin-cli) | `devin-cli` | full | partial | official docs |
| [Craft Agents (craft.do)](#craft-agents) | `craft-agents` | partial | full | source code |

## Command hook that can block and ask

The same kind of integration as Claude Code: add an entry to a settings file and run `hook.py`. The reply format differs for some.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Qwen Code](#qwen-code) | `qwen-code` | full | full | source code |
| [GitHub Copilot CLI](#copilot-cli) | `copilot-cli` | full | full | official docs |
| [Junie CLI (JetBrains)](#junie) | `junie` | full | full | official docs |
| [Google Antigravity (App, IDE and CLI agy)](#antigravity) | `antigravity` | full | partial | official docs |
| [Gemini CLI](#gemini-cli) | `gemini-cli` | full | full | source code |
| [Hermes Agent (Nous Research)](#hermes) | `hermes` | full | full | source code |
| [Qoder CLI](#qoder) | `qoder` | full | full | official docs |
| [CodeBuddy Code](#codebuddy) | `codebuddy` | full | partial | official docs |
| [MiniMax Code](#minimax-code) | `minimax-code` | full | partial | source code |
| [Muse Code](#muse-code) | `muse-code` | full | partial | official docs |
| [TRAE (ByteDance desktop app)](#trae) | `trae` | full | partial | official docs |
| [Kiro CLI (formerly Amazon Q Developer CLI)](#kiro-cli) | `kiro-cli` | full | partial | official docs |
| [Kiro (IDE)](#kiro) | `kiro` | full | partial | official docs |
| [Codewhale](#codewhale) | `codewhale` | partial | full | source code |
| [DeepSeek Harness (dsh)](#deepseek-harness) | `deepseek-harness` | full | full | source code |

## Command hook that can block, but not reliably ask

As above, but an "ask" rule has to become a block, or be left out, because "ask" would let the call run or do nothing.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Factory Droid](#factory-droid) | `factory-droid` | full | full | official docs |
| [goose](#goose) | `goose` | full | full | source code |
| [Crush](#crush) | `crush` | full | full | source code |
| [Kimi Code](#kimi-code) | `kimi-code` | full | full | source code |
| [Mistral Vibe](#mistral-vibe) | `mistral-vibe` | full | partial | source code |
| [Augment (VS Code / JetBrains extension + Auggie CLI)](#augment) | `augment` | full | partial | official docs |
| [OpenHands (Agent Canvas; older OpenHands CLI)](#openhands) | `openhands` | full | full | source code |
| [Mastra Code](#mastracode) | `mastracode` | full | partial | source code |
| [Command Code](#command-code) | `command-code` | partial | full | official docs |
| [Letta Code](#letta) | `letta` | full | partial | source code |
| [Reasonix](#reasonix) | `reasonix` | full | full | source code |

## Needs a small plugin

No usable command hook. Deckard would install a plugin file that passes each call to `hook.py` and applies the answer.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Pi coding agent](#pi) | `pi` | full | full | official docs |
| [OpenCode](#opencode) | `opencode` | full | full | source code |
| [OpenClaw](#openclaw) | `openclaw` | full | full | official docs |
| [Oh My Pi (omp)](#oh-my-pi) | `oh-my-pi` | full | full | source code |
| [Kilo Code (VS Code extension + kilo CLI)](#kilo-code) | `kilo-code` | full | full | source code |
| [Cline (VS Code extension + CLI)](#cline) | `cline` | full | full | source code |
| [Amp](#amp) | `amp` | partial | partial | official docs |
| [Maki](#maki) | `maki` | full | partial | source code |
| [Octomind](#octomind) | `octomind` | full | full | source code |
| [Open WebUI](#open-webui) | `open-webui` | partial | partial | source code |

## Can be watched, not guarded

No hook that runs before a tool call. Some have fixed allow or deny rules in their own settings.

| Agent | Catalog id | Guard | Watch | Based on |
| --- | --- | --- | --- | --- |
| [Amazon Q Developer (VS Code extension)](#amazon-q) | `amazon-q` | rules | full | source code |
| [Warp (terminal app and Warp Agent CLI)](#warp) | `warp` | rules | partial | source code |
| [Prime Agent](#prime-agent) | `prime-agent` | none | partial | source code |
| [Pinvou Agent](#pinvou-agent) | `pinvou-agent` | rules | partial | source code |
| [Aider](#aider) | `aider` | none | partial | source code |
| [SWE-agent (and mini-SWE-agent)](#swe-agent) | `swe-agent` | none | partial | source code |
| [Continue (VS Code / JetBrains extension + cn CLI)](#continue) | `continue` | rules | full | source code |
| [Roo Code (VS Code extension)](#roo-code) | `roo-code` | rules | full | source code |
| [Sourcegraph Cody (VS Code extension)](#cody) | `cody` | rules | partial | source code |
| [Grok Bot](#grok-bot) | `grok-bot` | rules | partial | official docs |

## Detect only

Nothing local to read or hook was found, the agent runs in the cloud, or the product is retired. Browser policy can limit some of the extensions by site.

| Agent | Catalog id | What was found |
| --- | --- | --- |
| Perplexity Comet | `perplexity-comet` | No hook, no local agent log and no user-editable MCP config found. Limits are per-site settings or enterprise policy. The only stream of agent actions is Perplexity's enterprise audit log. |
| Perplexity desktop app (Mac, Windows) | `perplexity-desktop` | A new app replaced the older Mac app in 2026. It can work on local files and run commands in a sandbox, but no hook or local log is documented. It no longer accepts local command-based MCP servers on Mac, so a local MCP proxy is not an option there. |
| Dia (The Browser Company) | `dia` | No hook and no local log found. Dia's 'Browser Use (Autopilot)' acts in the user's signed-in browser on macOS. Device policy can switch Dia's AI off on chosen domains; activity logs go only to an organization's S3 bucket. |
| Opera Neon | `opera-neon` | No hook or local agent log found for Neon's own agent. Neon can act as an MCP server that other AI clients drive, so that traffic can be watched from the client's side. |
| Orion (Kagi) | `orion` | Not an agent: Kagi says Orion ships with no built-in AI code in its core. There is nothing to hook or monitor. It can run extensions that are agents. |
| ChatGPT browser extension | `chatgpt-extension` | Connects Chrome, Edge, Brave, Opera or Vivaldi to the ChatGPT desktop app. It has no hook of its own. Site approvals and lists are kept in the desktop app. |
| HARPA AI | `harpa` | A browser extension with no local hook or log found. It differs from the others in having GRID, a remote API that can make it run web tasks. |
| Monica | `monica` | A browser extension with no local hook, log or MCP config found. Only browser policy can limit it. |
| Sider | `sider` | A browser extension with no local hook, log or MCP config found. Only browser policy can limit it. |
| Merlin AI | `merlin` | A browser extension with no local hook or log found. Only browser policy can limit it. |
| Manus (Manus Studio) | `manus` | The desktop app runs terminal commands on this computer while planning in the cloud. It has built-in permission modes but no documented hook or local log. |
| Muse for Mac | `muse-desktop` | Muse acts in Mac apps and files after opt-in through macOS permissions and per-app access levels. No hook or local activity log was found documented. |
| Hark | `hark` | Hark's agent works on Hark's own cloud computer and the desktop app is a client. No local hook, log or setting was found documented. |
| Momentic Mo | `momentic-qa` | Mo runs in Momentic's cloud; the local `qa` command is only a client. There is no documented hook, and a session can only be watched through the logged-in CLI. |
| Jules Tools (Google) | `jules` | The CLI is a remote control for agents that run in Google's cloud. There are no local tool calls to hook or read. |
| Gemini Code Assist (VS Code / JetBrains extension) | `gemini-code-assist` | Being wound down in favour of Antigravity. Agent mode in VS Code uses Gemini CLI code, but only static tool rules are documented; Gemini CLI hooks should not be assumed to run there. |
| CodeGPT (VS Code extension) | `codegpt` | Closed source with no documented hook, log or export. Tools can only be enabled or auto-approved in its settings screen. |
| BLACKBOX AI (two VS Code extensions + CLI) | `blackbox` | No documentation of a hook or a local transcript was found for any surface, and the public docs and CLI source are gone or unreachable. Treat it as detect-only. |
| Letta server (Docker) | `letta-server` | The retired Letta V1 API server, which hosts agents behind a REST API. Letta now points people to Letta Code. |

**Guard:** full = a hook sees and can block every built-in tool call; partial = only some tools or parts of the product; rules = only fixed allow or deny settings; none = nothing. **Watch:** full = tool calls with their arguments can be read locally; partial = some of that.

## Details

<a id="claude-code"></a>
### Claude Code

Integrated today.

- **Hook:** Command hook
- **Where it goes:** ~/.claude/settings.json
- **Event:** PreToolUse
- **To block:** Exit 2
- **To ask:** hookSpecificOutput.permissionDecision "ask"
- **Sessions:** ~/.claude/projects/\*\*/\*.jsonl
- **Format:** JSONL
- **Running sessions:** ~/.claude/sessions/&lt;pid>.json

<a id="codex-cli"></a>
### Codex CLI

Integrated today, except that "ask" rules do not work: Codex rejects the reply and runs the call.

- **Hook:** Command hook
- **Where it goes:** ~/.codex/hooks.json
- **Event:** PreToolUse
- **To block:** Exit 2
- **To ask:** Not supported: the hook run is marked failed and the call goes ahead (checked in the 0.179.0 source)
- **Approval step:** The user has to trust the hook once; any change to it needs trusting again
- **Sessions:** ~/.codex/sessions/\*\*/\*.jsonl
- **Format:** JSONL
- **Running sessions:** The rollout file a live Codex process holds open
- **Sources:** [1](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/hooks/src/engine/output_parser.rs), [2](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/hooks/src/events/pre_tool_use.rs)

<a id="claude-desktop"></a>
### Claude Desktop

Three surfaces. The Code tab is Claude Code: it uses ~/.claude/settings.json hooks and writes ~/.claude/projects, so Deckard's Claude support should already cover local Code sessions. Cowork does not load ~/.claude/settings.json; hooks reach it only inside a plugin (with known holes), and local Cowork sessions leave a readable audit.jsonl. Classic Chat has no hook, only MCP servers that could be wrapped.

- **Hook:** CODE TAB (local): Claude Code hooks, full. COWORK: hooks/hooks.json inside a plugin added to the claude.ai account (documented as 'Loads'); user settings hooks do not fire. CHAT: plugin hooks ignored, except in the unified Claude experience (chat and Cowork merged).
- **Where it goes:** Code: ~/.claude/settings.json (also project .claude/settings.json and managed settings). Cowork: hooks/hooks.json in a plugin uploaded or installed at Customize > Plugins; no local file path to edit. Chat MCP servers (for an MCP proxy): macOS ~/Library/Application Support/Claude/claude_desktop_config.json, Linux ~/.config/Claude/claude_desktop_config.json
- **Event:** PreToolUse
- **To block:** Exit 2, or JSON hookSpecificOutput.permissionDecision "deny"
- **To ask:** JSON permissionDecision "ask" (Code tab). Not verified in Cowork
- **Covers:** Code tab: shell, file and MCP tools, as in the CLI. Cowork: command hooks on PreToolUse were reported running on every tool call in a full-mode cloud session, but plugin hooks do not run before a task's first tool call, never run in cloud sessions started in 'tool server' mode, and mcp_tool hooks never run. In Cowork the shell tool can be named mcp__workspace__bash (documented for 3P). Hooks in Cowork cloud sessions run in the cloud VM, so a script on the user's machine is not reachable there.
- **If the hook fails:** the call runs
- **Since:** Code tab: no separate start version found. Cowork plugin hooks: did not fire in Feb-Mar 2026 reports; documented as loading by Dec 2026; exact version unknown
- **Approval step:** None found for user settings hooks in the Code tab. Cowork: the user must install the plugin
- **Sessions:** Code tab: ~/.claude/projects/&lt;project>/&lt;session-id>.jsonl (plus session records in claude-code-sessions/ under the app data directory). Cowork run on this computer: macOS ~/Library/Application Support/Claude/local-agent-mode-sessions/&lt;org>/&lt;session>/local_&lt;id>/audit.jsonl (standard app; path from a user report); 3P deployments: ~/Library/Application Support/Claude-3p/ or ~/.config/Claude-3p/ + local-agent-mode-sessions/.../&lt;first 8 of uuid or local_uuid>/audit.jsonl (official). Cowork cloud sessions and standard Chat: no local transcript established.
- **Format:** JSONL, unencrypted. The Cowork audit.jsonl is documented (for 3P) to hold prompts, responses, tool inputs and results, and permission decisions
- **Running sessions:** Not established for the desktop app; for the Code tab use whatever Deckard uses for Claude Code
- **Also:** MCP proxy: wrap stdio servers in claude_desktop_config.json. The proxy sees only calls to that server: not remote connectors, desktop extensions (.mcpb), built-in tools, computer use, or the built-in browser. The Code tab also loads these servers, so its calls would be seen twice (hook and proxy); App logs: macOS ~/Library/Logs/Claude, Linux ~/.config/Claude/logs: main.log, mcp.log (connections), mcp-server-&lt;NAME>.log (that server's stderr). Not a tool-call log; Cowork OpenTelemetry (Team/Enterprise, set by an admin under Organization settings > Data and privacy): tool_result and tool_decision events; tool arguments only if 'Tool inputs' content capture is on. Collector settings do not apply to Code tab sessions, which have Claude Code's own telemetry; Compliance API (Enterprise) returns Cowork session transcripts on request; Device policy: macOS managed preferences com.anthropic.claudefordesktop, Linux /etc/claude-desktop/managed-settings.json; keys such as disabledBuiltinTools, builtinToolPolicy, isLocalDevMcpEnabled, managedMcpServers.toolPolicy. These are documented for third-party (3P) deployments; which apply to standard sign-in was not established; Claude Code managed settings hooks: documented for 3P to run in tasks, chats and local Code sessions. For standard Cowork, one user reports they work locally and not in the cloud; Linux: official beta (apt/.deb for Ubuntu and Debian) with Chat, Cowork (QEMU/KVM VM) and Code. Code sessions over SSH run on the remote host and cloud sessions in the cloud, so local hooks and logs do not cover them
- **Not established:** Documentation of audit.jsonl covers 3P deployments; for the standard app the path rests on a user's GitHub issue (macOS). Linux path for the standard app is not sourced. No document says whether 'ask' works in a Cowork hook, or whether a locally run Cowork task runs plugin hooks on the host or in its VM.
- **Sources:** [1](https://code.claude.com/docs/en/desktop), [2](https://code.claude.com/docs/en/desktop-linux), [3](https://code.claude.com/docs/en/hooks), [4](https://code.claude.com/docs/en/sessions), [5](https://claude.com/docs/plugins/platform-support), [6](https://claude.com/docs/third-party/claude-desktop/hooks), [7](https://claude.com/docs/third-party/claude-desktop/data-storage), [8](https://claude.com/docs/third-party/claude-desktop/configuration), [9](https://claude.com/docs/third-party/claude-desktop/configuration-format), [10](https://claude.com/docs/cowork/monitoring), [11](https://modelcontextprotocol.io/docs/develop/connect-local-servers), [12](https://github.com/anthropics/claude-code/issues/40495), [13](https://github.com/anthropics/claude-code/issues/63360), [14](https://github.com/anthropics/claude-code/issues/111902), [15](https://github.com/anthropics/claude-code/issues/113942), [16](https://github.com/anthropics/claude-code/issues/107077), [17](https://github.com/anthropics/claude-code/issues/66835)

<a id="chatgpt-desktop"></a>
### ChatGPT desktop app (with Codex)

The new app (com.openai.codex) contains Chat, Work and Codex. Its Codex surface shares ~/.codex with the CLI: config.toml, hooks.json and sessions. So Deckard's Codex support should largely carry over, once the hook is trusted. Cloud-run Work and Chat are not covered.

- **Hook:** Codex lifecycle hooks. Docs: 'Local-only Work and Codex threads continue to support their existing hooks when both orchestration and execution are local.' Work orchestrated in the cloud supports only admin-set MCP hooks, even when it acts on the user's computer.
- **Where it goes:** $CODEX_HOME/hooks.json (default ~/.codex/hooks.json) or [hooks] in ~/.codex/config.toml; system-wide /etc/codex/hooks.json; trusted project .codex/hooks.json; plugins
- **Event:** PreToolUse (also PermissionRequest)
- **To block:** Exit 2 with reason on stderr, or hookSpecificOutput.permissionDecision "deny", or {"decision":"block"}
- **To ask:** NOT SUPPORTED: permissionDecision "ask" is parsed, the hook run is marked failed, and the tool call CONTINUES. PermissionRequest can allow or deny, but only when Codex was already going to ask
- **Covers:** Shell (as Bash), apply_patch, MCP tools, most local function tools. Not hosted tools such as WebSearch, not calls made by MCP App widgets, not some specialised paths. Coverage of computer use and browser use through hooks not established
- **If the hook fails:** the call runs
- **Since:** No start version for the desktop app found; users report hooks running in the desktop app with 0.128.0-alpha.1 (2026)
- **Approval step:** Yes. A non-managed hook is skipped until the user reviews and trusts its exact hash; any change needs a new review. CLI: /hooks. App: 'Review hooks' in the composer or Settings > Hooks. An open Windows report (Sept 2026) says the app shows an untrusted hook as enabled and cannot trust it, only the CLI can
- **Sessions:** ~/.codex/sessions (archived: ~/.codex/archived_sessions), under $CODEX_HOME. Listed in the desktop app's own troubleshooting page. App log on macOS: ~/Library/Logs/com.openai.codex/YYYY/MM/DD
- **Format:** JSONL rollout files, as the Codex CLI; the docs warn the transcript format is not a stable interface
- **Running sessions:** Not established for the app
- **Also:** OpenTelemetry: [otel] in config.toml or requirements.toml; the docs name the Codex CLI and the macOS desktop app. Browser Use can emit events for site access, uploads and downloads; MCP servers live in ~/.codex/config.toml [mcp_servers], so a proxy could be put there; it would see only that server's calls. Hooks already see model-made MCP calls; Managed policy: requirements.toml (system file, cloud, or macOS MDM domain com.openai.codex keys config_toml_base64 / requirements_toml_base64); managed hooks need no user trust; Built-in browser takes Chrome policies such as URLBlocklist: macOS domain com.openai.codex, Linux /etc/opt/codex/policies/managed/; Compliance API covers supported cloud records, not a full record of local actions; ChatGPT Classic (com.openai.chat) is retired on 30 January 2027; no hook or readable local log found for it. An official Linux app exists (deb, rpm, Arch); The app bundles its own Codex version, which can differ from the CLI on PATH
- **Not established:** Not confirmed whether local Work threads are written to ~/.codex/sessions like Codex threads. com.openai.chat as the Classic bundle id comes from the catalog, not from a source seen here. The Codex engine is open source; the app is not.
- **Sources:** [1](https://learn.chatgpt.com/docs/hooks), [2](https://learn.chatgpt.com/docs/reference/troubleshooting), [3](https://learn.chatgpt.com/docs/enterprise/managed-configuration), [4](https://learn.chatgpt.com/docs/enterprise/desktop-browser-policies), [5](https://learn.chatgpt.com/docs/enterprise/chatgpt-work-local-security), [6](https://learn.chatgpt.com/docs/linux/linux-app), [7](https://help.openai.com/en/articles/20001276-moving-to-the-new-chatgpt-desktop-app), [8](https://9to5mac.com/2026/11/02/openai-is-retiring-chatgpt-classic-app-will-soon-combine-chat-and-work-tabs-in-new-app), [9](https://github.com/openai/codex/issues/47283), [10](https://github.com/openai/codex/issues/21639)

<a id="claude-in-chrome"></a>
### Claude in Chrome (extension)

No local hook or local log of its own. When Claude Code drives it, its actions are mcp__claude-in-chrome__\* tool calls, so a Claude Code PreToolUse hook can cover those. The side panel used directly can only be limited by site lists and Chrome policy.

- **Hook:** Driven from Claude Code (CLI /chrome or Desktop Code tab): Claude Code hooks matching mcp__claude-in-chrome__.\*. Side panel: no hook documented for the classic panel; where it runs as a Cowork session it supports the user's plugins, so the Cowork plugin-hook caveats would apply (hooks there not confirmed).
- **Where it goes:** ~/.claude/settings.json (Claude Code only)
- **Event:** PreToolUse, matcher mcp__claude-in-chrome__.\*
- **To block:** As Claude Code: exit 2 or permissionDecision "deny"
- **To ask:** As Claude Code: permissionDecision "ask"
- **Covers:** Only browser actions requested by Claude Code. Not the side panel
- **If the hook fails:** the call runs
- **Sessions:** Claude Code sessions only: ~/.claude/projects/&lt;project>/&lt;session-id>.jsonl. Nothing found for the side panel
- **Format:** JSONL
- **Running sessions:** Native messaging host manifest shows the Claude Code link is set up, not that it is live: macOS ~/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.anthropic.claude_code_browser_extension.json, Linux ~/.config/google-chrome/NativeMessagingHosts/com.anthropic.claude_code_browser_extension.json
- **Also:** Team/Enterprise: organization allowlist and blocklist of sites (server side); also governs the built-in browser in Claude Desktop; Chrome managed policy forceLoginOrgUUID limits which organization the extension can sign in to; Claude Code managed setting deniedMcpServers can block the claude-in-chrome server; A stdio MCP proxy does not fit: this server is built in, not configured in a file the user edits (inference from the setup docs); Chrome policy ExtensionSettings (keyed by extension id): runtime_blocked_hosts / runtime_allowed_hosts (max 100 entries each) stop an extension injecting script into, reading cookies of, or changing requests to listed sites. A static host rule, not a view of actions; it needs root/MDM; Policy location: Linux Chrome /etc/opt/chrome/policies/managed/\*.json, Chromium /etc/chromium/policies/managed/\*.json; macOS managed preferences com.google.Chrome (per-extension settings com.google.Chrome.extensions.&lt;id>). Other Chromium browsers use their own locations; Managed storage ('3rdparty' -> 'extensions' -> &lt;id>) only has effect for keys the extension itself declares
- **Not established:** No source found on what the side panel stores locally, nor on hooks firing in side-panel Cowork sessions. That the hook matcher covers these tools follows from the documented mcp__ tool names; no page shows that exact example.
- **Sources:** [1](https://code.claude.com/docs/en/chrome), [2](https://code.claude.com/docs/en/hooks), [3](https://support.claude.com/en/articles/13065128-claude-in-chrome-admin-controls), [4](https://support.google.com/chrome/a/answer/9867568), [5](https://www.chromium.org/administrators/configuring-policy-for-extensions/)

<a id="grok"></a>
### Grok Build (xAI)

Has Claude-style PreToolUse hooks with block and ask, and by default also loads ~/.claude/settings.json hooks, so Deckard's Claude hook may already run in Grok. Sessions are JSONL.

- **Hook:** Command or HTTP hook
- **Where it goes:** ~/.grok/hooks/\*.json with the Claude shape {"hooks":{"PreToolUse":[{matcher, hooks:[{type,command,timeout,failClosed}]}]}}; or [[hooks.PreToolUse]] in ~/.grok/config.toml; or the imported ~/.claude/settings.json
- **Event:** PreToolUse; stdin has camelCase keys plus snake_case aliases (tool_name, tool_input, session_id, transcript_path, permission_mode, hook_event_name:'PreToolUse')
- **To block:** Exit 2, or decision/hookSpecificOutput.permissionDecision 'deny'
- **To ask:** hookSpecificOutput.permissionDecision 'ask' (or decision 'ask'); forces a prompt even in always-approve mode. In dontAsk mode it becomes a denial; a client that auto-answers every prompt still approves.
- **Covers:** Every tool call: run_terminal_command, read_file, search_replace, MCP as mcp__server__tool. Matchers accept Claude names (Bash, Read, Edit, Write), but tool_name in the payload is Grok's own name.
- **If the hook fails:** the call runs
- **Approval step:** Folder trust: in an interactive session even user-level hooks, including those from ~/.claude, wait until the folder is trusted (/hooks-trust, --trust; stored in ~/.grok/trusted_folders.toml). Headless runs count the folder as trusted for user-level hooks.
- **Sessions:** ~/.grok/sessions/&lt;encoded-cwd>/&lt;session-id>/updates.jsonl
- **Format:** JSONL of ACP session updates (conversation and tool calls); chat_history.jsonl holds raw model messages; summary.json holds title, model and times; subagents/ holds child metadata
- **Running sessions:** ~/.grok/active_sessions.json lists open sessions (mentioned in the docs; row fields not documented, and absent on the machine checked).
- **Also:** Turn off the Claude import with [compat.claude] hooks = false in ~/.grok/config.toml; The same command found in several places runs once per call; failClosed: true per hook; default timeout is 5 s, short for a Python hook; Inputs over 128 KiB are cut and flagged toolInputTruncated; OpenTelemetry export to your own collector ([telemetry] otel_\*), arguments only with content gates on; allow/ask/deny rules in config.toml; requirements.toml for managed policy with enforced hooks; `grok inspect` lists loaded hooks; --output-format streaming-json; ACP via `grok agent stdio`
- **Not established:** Based on the docs shipped with the install, not on its source. Version that introduced hooks and the fields of active_sessions.json not established. Public repo was last pushed 2026-09-29, so it may lag the binary.
- **Sources:** Grok's bundled docs: user-guide/10-hooks.md, Grok's bundled docs: user-guide/17-sessions.md, Grok's bundled docs: user-guide/05-configuration.md, Grok's bundled docs: user-guide/24-monitoring-usage.md, [5](https://github.com/xai-org/grok-build)

<a id="cursor"></a>
### Cursor (Grok Build desktop app)

Renamed Grok Build desktop app on 2026-11-30, but hooks still live in ~/.cursor/hooks.json. preToolUse can block every tool; asking works only for shell and MCP calls. It also runs hooks from ~/.claude/settings.json by default.

- **Hook:** Command (or LLM prompt) hooks in hooks.json; hot-reloaded
- **Where it goes:** ~/.cursor/hooks.json (user, macOS and Linux); .cursor/hooks.json (project); enterprise: /Library/Application Support/Cursor/hooks.json (macOS), /etc/cursor/hooks.json (Linux)
- **Event:** preToolUse (all tools); beforeShellExecution, beforeMCPExecution, beforeReadFile
- **To block:** Exit 2, or {"permission":"deny","user_message":...,"agent_message":...}. Claude's nested hookSpecificOutput form is also accepted.
- **To ask:** {"permission":"ask"} works in beforeShellExecution and beforeMCPExecution. For preToolUse it is accepted but NOT enforced.
- **Covers:** preToolUse fires for Shell, Read, Write, MCP, Task and the rest.
- **If the hook fails:** the call runs
- **Approval step:** None for user hooks. Project hooks need a trusted workspace.
- **Sessions:** ~/.cursor/projects/&lt;project>/agent-transcripts/&lt;uuid>/ (JSONL, with subagents/ inside; older flat .txt files); IDE chats also in ~/Library/Application Support/Cursor/User/globalStorage/state.vscdb (macOS) or ~/.config/Cursor/User/globalStorage/state.vscdb (Linux)
- **Format:** JSONL transcripts; SQLite
- **Running sessions:** Not established.
- **Also:** FAIL MODE DETAIL: crash, timeout and other exit codes fail open unless failClosed: true; malformed output blocks; Reads ~/.claude/settings.json when 'Include Third-Party Plugins, Skills, and Other Configs' is on (default), so Deckard's Claude hook may already run here; its 'ask' answer would then not prompt; CLI: the grok terminal UI replaces cursor-agent. It uses ~/.grok/hooks/\*.json with PreToolUse, and also reads .claude/settings.json and .cursor/hooks.json hooks (default on); Hook input includes transcript_path (null if transcripts are disabled) and conversation_id; ~/.cursor/permissions.json and ~/.cursor/sandbox.json; postToolUse, subagentStart/Stop and sessionStart/End hooks can also feed monitoring
- **Not established:** Transcript paths and format come from a third-party parser and forum posts; the rewritten Agents Window's storage was not verified, nor whether tool results are included. Forum reports say legacy cursor-agent 2026.08.11 did not run user hooks on Windows and Linux; no official confirmation of a fix found. 'Since' version not established.
- **Sources:** [1](https://cursor.com/docs/hooks.md), [2](https://cursor.com/docs/reference/third-party-hooks.md), [3](https://docs.x.ai/build/features/hooks.md), [4](https://forum.cursor.com/raw/179623), [5](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/cursor-agent.md), [6](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/cursor.md), [7](https://forum.cursor.com/t/cursor-cli-hooks/148511)

<a id="windsurf"></a>
### Devin Desktop (formerly Windsurf)

Renamed Devin Desktop on 2026-06-02, and its Cascade agent was removed in v3.9.19 (2026-09-08). Its replacement, Devin Local, has PreToolUse hooks and reads ~/.claude/settings.json hooks by default. The old Windsurf hooks.json applied to Cascade.

- **Hook:** Command or prompt hooks, shared with Devin CLI
- **Where it goes:** ~/.config/devin/config.json, hooks key (user, macOS and Linux); .devin/hooks.v1.json (project). Old Cascade path ~/.codeium/windsurf/hooks.json is legacy
- **Event:** PreToolUse
- **To block:** Exit 2, or {"decision":"block","reason":...}.
- **To ask:** No 'ask' output is documented; decisions are approve or block.
- **Covers:** Matcher on tool_name: exec, edit, mcp__&lt;server>__&lt;tool> and others; empty matches all.
- **If the hook fails:** the call runs
- **Since:** Devin Local (June 2026)
- **Approval step:** Hooks do not load in a workspace opened in Restricted Mode.
- **Sessions:** ~/.local/share/devin/cli/sessions.db (documented by third parties for Devin CLI; official docs show the same layout under cli-federal for air-gapped builds)
- **Format:** SQLite (message_nodes with chat_message.tool_calls)
- **Running sessions:** Not established. Log files are named devin_&lt;timestamp>_&lt;pid>.log in ~/.local/share/devin/cli/logs/.
- **Also:** Reads ~/.claude/settings.json, ~/.claude/settings.local.json and ~/.claude.json hooks (read_config_from.claude, default true), so Deckard's Claude hook may already run; tool names differ (exec, not Bash); Hosts other agents over ACP (Codex, Claude Agent, OpenCode); those follow their own hooks; Permission rules in Devin config; devin --export writes the conversation after each turn (ATIF JSON); PostToolUse hook gives tool_response
- **Not established:** Whether Devin Desktop sessions land in the same sessions.db as the CLI on a standard build was not confirmed. How a Claude-style permissionDecision "ask" or "deny" answer is treated is not documented; exit 2 is safe. Users on versions before 3.9.19 may still have Cascade.
- **Sources:** [1](https://docs.devin.ai/desktop/cascade/hooks.md), [2](https://docs.devin.ai/cli/extensibility/hooks/overview.md), [3](https://docs.devin.ai/cli/extensibility/hooks/lifecycle-hooks.md), [4](https://docs.devin.ai/cli/reference/configuration/read-config-from.md), [5](https://docs.devin.ai/desktop/changelog.md), [6](https://devin.ai/blog/windsurf-is-now-devin-desktop), [7](https://docs.devin.ai/federal/air-gapped/on-disk-formats.md), [8](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/devin.md)

<a id="devin-cli"></a>
### Devin CLI (Cognition)

Claude-style PreToolUse hooks that can block, and by default it also loads ~/.claude/settings.json, so Deckard's Claude hook may already run there. Asking from a hook is not documented.

- **Hook:** Command hook (or LLM prompt hook)
- **Where it goes:** ~/.config/devin/config.json, key "hooks"; project .devin/hooks.v1.json; also imports ~/.claude/settings.json, ~/.claude/settings.local.json and ~/.claude.json
- **Event:** PreToolUse; stdin {hook_event_name, tool_name, tool_input, session_id, prompt_id}. cwd is not listed; DEVIN_PROJECT_DIR is in the environment.
- **To block:** Exit 2 (stderr is the reason), or {"decision":"block","reason":...}
- **To ask:** Not documented: decision is only 'approve' or 'block'. What Claude's permissionDecision 'ask' does here is unknown; test it. An ask rule in permissions settings does prompt.
- **Covers:** All tools by regex on Devin's names: exec (shell), edit, mcp__server__tool. A Claude matcher 'Bash' is not said to match exec.
- **If the hook fails:** the call runs
- **Since:** Claude settings hooks and .devin/hooks.v1.json are in the oldest part of the stable changelog; versions not pinned
- **Approval step:** No per-hook approval documented. Workspace trust applies to the folder; --print fails in an untrusted one.
- **Format:** SQLite sessions database (DEVIN_SESSIONS_DIR moves it); experimental DEVIN_SESSION_STORE=files keeps files instead
- **Running sessions:** `devin list --format json` lists sessions; per-process debug logs at ~/.local/share/devin/cli/logs/devin_&lt;timestamp>_&lt;pid>.log
- **Also:** Turn off the Claude import with read_config_from.claude = false; fail_closed: true per hook (documented in the changelog); PostToolUse hook gives tool_input and tool_response: the best monitoring route; --export [PATH] writes the conversation after each turn (ATIF format); `devin acp`; allow/ask/deny permission rules; machine-wide system.json policy; The air-gapped federal build writes audit JSONL at ~/.local/share/devin/cli-federal/audit/audit.jsonl and sessions at ~/.local/share/devin/cli-federal/sessions.db
- **Not established:** The standard CLI's sessions database path is not in the docs, only the federal build's; ~/.local/share/devin/cli/sessions.db is a likely guess and was left out. Its schema, and the effect of an 'ask' reply, are unknown. The npm package name 'devin' was not checked.
- **Sources:** [1](https://docs.devin.ai/cli/extensibility/hooks/overview.md), [2](https://docs.devin.ai/cli/extensibility/hooks/lifecycle-hooks.md), [3](https://docs.devin.ai/cli/reference/configuration/read-config-from.md), [4](https://docs.devin.ai/cli/changelog/stable.md), [5](https://docs.devin.ai/cli/reference/commands.md), [6](https://docs.devin.ai/federal/air-gapped/on-disk-formats.md)

<a id="craft-agents"></a>
### Craft Agents (craft.do)

No user hook of its own: hook events in automations.json are accepted but never run. Its Claude sessions use the Claude Agent SDK with default settings, so Deckard's Claude hook probably runs there.

- **Hook:** No own hook. Claude-backed sessions pass no settingSources to the Claude Agent SDK, whose documented default is to load user, project and local settings, including hooks in ~/.claude/settings.json
- **Where it goes:** ~/.claude/settings.json (Claude-backed sessions only)
- **Event:** PreToolUse, through the Claude Agent SDK
- **To block:** As in Claude Code (exit 2)
- **To ask:** Uncertain: Craft runs the SDK in bypassPermissions mode and does its own prompts in an internal PreToolUse hook
- **Covers:** Claude-backed sessions only. Sessions on the Pi backend (Google, ChatGPT, Copilot, OpenAI keys) are not covered
- **If the hook fails:** the call runs
- **Sessions:** ~/.craft-agent/workspaces/&lt;id>/sessions/&lt;session id>/session.jsonl
- **Format:** JSONL: line 1 header, then messages with toolName, toolInput and toolResult
- **Running sessions:** ~/.craft-agent/.server.lock holds a pid, for the headless server only
- **Also:** Claude-backed sessions also leave SDK transcripts in ~/.claude/projects, so Deckard may already show them as Claude Code sessions; permissions.json per workspace has allow patterns and blockedTools, for Explore mode; automations.json runs scripts on app events such as labels and schedules, not on tool calls; craft-cli can listen to session events on a headless server over WebSocket
- **Not established:** That the Claude hook runs is inferred from Craft omitting settingSources plus the SDK docs; it was not observed. Fail mode is Claude Code's, not checked in Craft. Whether session.jsonl is written during a tool call or after it was not checked.
- **Sources:** [1](https://raw.githubusercontent.com/craft-ai-agents/craft-agents-oss/main/packages/shared/src/agent/claude-agent.ts), [2](https://raw.githubusercontent.com/craft-ai-agents/craft-agents-oss/main/apps/electron/resources/docs/automations.md), [3](https://raw.githubusercontent.com/craft-ai-agents/craft-agents-oss/main/packages/shared/src/sessions/storage.ts), [4](https://raw.githubusercontent.com/craft-ai-agents/craft-agents-oss/main/apps/electron/resources/docs/permissions.md), [5](https://raw.githubusercontent.com/craft-ai-agents/craft-agents-oss/main/packages/server-core/src/bootstrap/headless-start.ts), [6](https://code.claude.com/docs/en/agent-sdk/claude-code-features.md)

<a id="qwen-code"></a>
### Qwen Code

The closest match to Claude Code: PreToolUse command hooks with allow, deny and a real ask, JSONL transcripts, and a per-process live-session registry.

- **Hook:** Command, HTTP and prompt hooks (stdin JSON, stdout JSON)
- **Where it goes:** ~/.qwen/settings.json, hooks key (user, macOS and Linux; QWEN_HOME overrides); .qwen/settings.json (project)
- **Event:** PreToolUse
- **To block:** Exit 2 with stderr reason, or hookSpecificOutput.permissionDecision "deny".
- **To ask:** permissionDecision "ask" prompts even in YOLO mode.
- **Covers:** All tools by runtime id (run_shell_command, write_file, ...); Claude names such as Bash accepted in matchers.
- **If the hook fails:** the call runs
- **Approval step:** None for user hooks. Project hooks need one-time approval of the exact config, or explicit folder trust.
- **Sessions:** ~/.qwen/projects/&lt;sanitized cwd>/chats/&lt;sessionId>.jsonl (QWEN_HOME / QWEN_RUNTIME_DIR override)
- **Format:** JSONL (records of type user, assistant, tool_result, system)
- **Running sessions:** ~/.qwen/sessions/&lt;pid>.json per live session, removed on exit; check the pid is alive. chats/&lt;sessionId>.runtime.json is never deleted, so it is not a liveness signal.
- **Also:** onFailure: "block" makes a hook fail closed; Payload tool_name is Qwen's own id, so scripts checking for Bash miss; qwen serve daemon; ACP mode; A running session picks up edited hooks only after /hooks or a restart
- **Not established:** Version that introduced hooks not established. A stale code comment names ~/.qwen/tmp/&lt;project_id>/chats, but the code writes under projects/. readsClaudeSettings is false because no such source is listed in the docs.
- **Sources:** [1](https://raw.githubusercontent.com/QwenLM/qwen-code/main/docs/users/features/hooks.md), [2](https://raw.githubusercontent.com/QwenLM/qwen-code/main/packages/core/src/config/storage.ts), [3](https://raw.githubusercontent.com/QwenLM/qwen-code/main/packages/core/src/services/chatRecordingService.ts), [4](https://raw.githubusercontent.com/QwenLM/qwen-code/main/packages/core/src/services/session-registry.ts)

<a id="copilot-cli"></a>
### GitHub Copilot CLI

A preToolUse hook can block or ask on every tool call and accepts Claude Code's PascalCase event format. Sessions are local JSONL event logs.

- **Hook:** Command or HTTP hooks (stdin JSON, stdout JSON)
- **Where it goes:** ~/.copilot/hooks/\*.json or the hooks key of ~/.copilot/settings.json ($COPILOT_HOME overrides); .github/hooks/\*.json (repo); /etc/github-copilot/policy.d/\*.json (admin policy, macOS and Linux)
- **Event:** preToolUse (camelCase payload) or PreToolUse (Claude-style snake_case payload and tool names)
- **To block:** Exit 2 (or any other non-timeout failure), or JSON permissionDecision "deny" with permissionDecisionReason.
- **To ask:** permissionDecision "ask" prompts the user; in autopilot and the cloud agent it is treated as deny.
- **Covers:** Every tool: shell, view/create/edit, MCP, task, and subagent calls (since 1.0.49).
- **If the hook fails:** the call is blocked
- **Since:** At least 0.0.396 (2026-01-27) for deny; fail-closed on errors since 1.0.57; exit 2 since 1.0.70
- **Approval step:** None found for user hooks. Repository hooks wait for folder trust.
- **Sessions:** ~/.copilot/session-state/&lt;session id>/events.jsonl; also ~/.copilot/session-store.db
- **Format:** JSONL event log; SQLite for cross-session data
- **Running sessions:** Not established; lock files under ~/.copilot are documented only for IDE integration.
- **Also:** FAIL MODE DETAIL: command-hook crashes and non-zero exits deny, but timeouts always fail open, and HTTP hooks fail open; Repo-level .claude/settings.json and .claude/settings.local.json hooks ARE read; user-level ~/.claude/settings.json is not in the documented source list; OpenTelemetry (COPILOT_OTEL_ENABLED, COPILOT_OTEL_FILE_EXPORTER_PATH); --output-format json (JSONL), --acp, SDK with tool.execution_start/complete events; Managed settings can set allowManagedHooksOnly, which blocks user hooks
- **Not established:** The CLI is closed source. That events.jsonl holds tool.execution_start with arguments is inferred from the SDK's persisted-event docs plus the config-directory page, not from a sample file. No live-session marker established.
- **Sources:** [1](https://docs.github.com/en/copilot/reference/hooks-configuration), [2](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference), [3](https://raw.githubusercontent.com/github/copilot-cli/main/changelog.md), [4](https://raw.githubusercontent.com/github/copilot-sdk/main/docs/features/streaming-events.md)

<a id="junie"></a>
### Junie CLI (JetBrains)

The CLI has PreToolUse command hooks very close to Claude Code's, able to block or ask and optionally fail closed. Sessions are local JSONL files.

- **Hook:** Command hook in the user config, Claude-style nested schema
- **Where it goes:** ~/.junie/config.json, or a file passed with --config-location
- **Event:** PreToolUse
- **To block:** Exit code 2, or JSON on stdout with decision "block" or "deny" plus reason
- **To ask:** JSON decision "ask": Junie pauses and asks the user to confirm
- **Covers:** Every tool call; leave the matcher out for all. Names are Claude-like (Bash, Read, Write, Edit, Glob, Grep), but some models edit through apply_patch, which an Edit|Write matcher misses. Runs in the TUI, batch and ACP.
- **If the hook fails:** the call runs
- **Since:** Unknown version
- **Approval step:** None for ~/.junie/config.json. Hooks in a project's .junie/config.json are ignored.
- **Sessions:** ~/.junie/sessions/&lt;id>/events.jsonl, index ~/.junie/sessions/index.jsonl (JUNIE_HOME moves the root)
- **Format:** JSONL of UI events: terminal, file-change, view-files, tool and MCP blocks with IN_PROGRESS / COMPLETED / FAILED status; blocks repeat, so de-duplicate by step id
- **Running sessions:** No lock file found. TaskState and block status in events.jsonl show activity; SessionStart and SessionEnd hooks also fire.
- **Also:** Set blockOnError: true on the hook to make it fail closed on crash or timeout; Default PreToolUse timeout is 10 s; PostToolUse does not fire for failed or blocked calls, nor in ACP; A PermissionRequest hook that exits 0 silently APPROVES the action, so do not register a logging-only hook there; Static rules in ~/.junie/allowlist.json; Junie keeps only the last 10 sessions, per search results from its docs
- **Not established:** The GitHub repo holds installers, not the source. The session path and format come from third-party readers. Whether the hook answer may be wrapped in hookSpecificOutput.permissionDecision, as Claude Code does, was not confirmed. Hooks are documented for the CLI only; the JetBrains IDE plugin is unverified, although third-party captures show IDE runs in the same sessions folder.
- **Sources:** [1](https://junie.jetbrains.com/docs/junie-cli-hooks.html), [2](https://junie.jetbrains.com/docs/junie-cli-configuration.html), [3](https://junie.jetbrains.com/docs/action-allowlist-junie-cli.html), [4](https://github.com/GitGuardian/ggshield/blob/main/rust/src/ai_discovery/junie.rs), [5](https://github.com/superbasedapp/observer/blob/main/internal/adapter/junie/records.go), [6](https://github.com/kenn-io/agentsview/blob/main/docs/configuration.md)

<a id="antigravity"></a>
### Google Antigravity (App, IDE and CLI agy)

One user-level hooks.json covers the App, the IDE and the CLI, with block and ask. A transcript.jsonl is written per conversation.

- **Hook:** Command hook
- **Where it goes:** ~/.gemini/config/hooks.json (shared by App, IDE and CLI). Shape: {"&lt;hook name>":{"PreToolUse":[{matcher, hooks:[{type,command,timeout}]}]}} - an extra name level compared with Claude
- **Event:** PreToolUse; stdin {toolCall:{id,name,args}, stepIdx, hookEventName, cwd, conversationId, workspacePaths, transcriptPath, ...}
- **To block:** Exit 0 with {"decision":"deny","reason":...}. Exit 2 does NOT block: any non-zero exit is an execution failure and the call goes on.
- **To ask:** {"decision":"ask"} respects earlier 'always allow'; {"decision":"force_ask"} always prompts
- **Covers:** Shell (run_command, args.CommandLine), files (read_file, write_file, edit_file), MCP (call_mcp_tool or mcp_&lt;server>_&lt;tool>), subagents, browser
- **If the hook fails:** the call runs
- **Since:** Fail-open for user hooks since CLI 1.5.25; before that errors blocked. SessionStart and portable hooks need newer versions (App 2.39.0).
- **Approval step:** None for the user-level file. Workspace .agents/hooks.json is blocked until the folder is trusted.
- **Sessions:** &lt;app data>/brain/&lt;conversationId>/.system_generated/logs/transcript.jsonl, where &lt;app data> is ~/.gemini/antigravity (App), ~/.gemini/antigravity-cli (CLI) or ~/.gemini/antigravity-ide (IDE)
- **Format:** JSONL; a transcript_full.jsonl also exists. Conversations are also kept in SQLite .db files
- **Running sessions:** No lock file documented. SessionStart and Stop hooks can report it; rootConversationId links subagents to their parent.
- **Also:** PostToolUse hook carries tool name, args, result and error: the safest source for monitoring; `agy -p --output-format stream-json`, ACP via `agy acp`; Deny > Ask > Allow permission lists; enterprise admins can require hooks, which stay fail-closed; Hooks in ~/.gemini/antigravity-cli/settings.json are not loaded; `/hooks` lists loaded hooks
- **Not established:** The GitHub repo holds only a changelog, README and examples, not the source. Whether transcript.jsonl has full tool arguments and results, and how it differs from transcript_full.jsonl, is not documented (toolCalls is null for that reason). Hooks' first version not pinned.
- **Sources:** [1](https://antigravity.google/docs/hooks), [2](https://antigravity.google/docs/permissions), [3](https://raw.githubusercontent.com/google-antigravity/antigravity-cli/main/CHANGELOG.md)

<a id="gemini-cli"></a>
### Gemini CLI

A BeforeTool command hook can block or ask on every tool call, and sessions are JSONL with tool calls. Free, Pro and Ultra users were moved to Antigravity CLI on 2026-06-18, so remaining users are mostly enterprise or paid API key.

- **Hook:** Command hooks in settings.json (stdin JSON, stdout JSON)
- **Where it goes:** ~/.gemini/settings.json (user, macOS and Linux); .gemini/settings.json (project); /etc/gemini-cli/settings.json (system, as documented)
- **Event:** BeforeTool
- **To block:** Exit 2 with reason on stderr, or exit 0 with {"decision":"deny","reason":...} ("block" is an alias).
- **To ask:** {"decision":"ask"} is handled in source (isAskDecision in hook-utils.ts), but the hooks reference documents only allow/deny.
- **Covers:** All built-in tools and MCP tools (mcp_&lt;server>_&lt;tool>); regex matcher on tool_name, e.g. run_shell_command, write_file, replace.
- **If the hook fails:** the call runs
- **Approval step:** User hooks: none found. Project hooks are fingerprinted and warn when new or changed.
- **Sessions:** ~/.gemini/tmp/&lt;project_hash>/chats/session-&lt;timestamp>-&lt;id>.jsonl; subagents in a subfolder named by the parent session id
- **Format:** JSONL (older versions: one JSON document per session)
- **Running sessions:** Not established; process name is gemini.
- **Also:** OpenTelemetry (telemetry.enabled, target local, outfile), including a gemini_cli.tool_call event; Policy engine: ~/.gemini/policies/\*.toml with allow/deny/ask_user; admin policies in /etc/gemini-cli/policies on Linux; Hook input includes transcript_path, session_id, cwd; BeforeTool timeout is in milliseconds, unlike Claude Code's seconds
- **Not established:** Exact version hooks shipped in was not pinned down. Docs say exit codes other than 0 and 2 only warn, but the source turns plain-text output with any exit code above 1 into a deny. Whether it reads ~/.claude/settings.json was not found (only a CLAUDE_PROJECT_DIR alias was). Live-session marker not looked for in depth.
- **Sources:** [1](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/hooks/index.md), [2](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/hooks/reference.md), [3](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/packages/core/src/hooks/hookRunner.ts), [4](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/packages/core/src/scheduler/hook-utils.ts), [5](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/packages/core/src/services/chatRecordingService.ts), [6](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/docs/reference/policy-engine.md), [7](https://raw.githubusercontent.com/google-gemini/gemini-cli/main/README.md)

<a id="hermes"></a>
### Hermes Agent (Nous Research)

A shell hook can see and block every tool call, and sessions with tool calls are in a local SQLite database. 0.21.1 cannot 'ask' from a shell hook; that needs 0.22.0 or a Python plugin.

- **Hook:** Shell hooks declared in config.yaml; alternatively a Python plugin in ~/.hermes/plugins using ctx.register_hook('pre_tool_call', ...)
- **Where it goes:** ~/.hermes/config.yaml, key hooks.pre_tool_call: a list of {command, matcher (regex, full match on tool name), timeout (default 60, max 300), fail_closed}. HERMES_HOME and profiles move it.
- **Event:** pre_tool_call; stdin JSON {hook_event_name:'pre_tool_call', tool_name, tool_input, session_id, cwd, extra}
- **To block:** Exit 2 (stderr is the message), or stdout {"decision":"block","reason":...} or {"action":"block","message":...}
- **To ask:** v0.22.0+: stdout {"action":"approve","message":...} sends the call to Hermes' human-approval gate. 0.21.1: shell hooks ignore it and the call RUNS; only Python plugins can return it there. Claude's hookSpecificOutput.permissionDecision (ask or deny) is not parsed in any version, so with exit 0 the call runs.
- **Covers:** All built-in and plugin tools, fired once per execution (shell tool is 'terminal', files are 'write_file', 'patch', 'read_file'). MCP tools go through the same dispatch, but the docs do not say so explicitly.
- **If the hook fails:** the call runs
- **Since:** Shell hooks added 2026-04-21 (commit 3988c3c2); shell-hook 'approve' first in tag v0.22.0
- **Approval step:** First use asks y/N at a TTY for each (event, command) pair, stored in ~/.hermes/shell-hooks-allowlist.json as {"approvals":[{event, command}]}. Without a TTY (gateway, cron) an unapproved hook is silently skipped unless --accept-hooks, HERMES_ACCEPT_HOOKS=1 or hooks_auto_accept: true. Editing the script does not void consent. Hooks are registered at start, so a restart is needed.
- **Sessions:** ~/.hermes/state.db
- **Format:** SQLite in WAL mode; table messages(session_id, role, content, tool_call_id, tool_calls JSON, tool_name, timestamp), table sessions
- **Running sessions:** ~/.hermes/runtime/active_sessions.json (leases with pid and surface; covers open but idle sessions). Path read from source; the folder was absent on the machine checked, so it may be written only in some cases.
- **Also:** fail_closed: true on the hook makes errors, timeouts and garbage output block; post_tool_call, subagent_start/subagent_stop, on_session_start/on_session_end hooks accept the same shell commands; hooks.outbound: signed HTTP POST of lifecycle events, notify-only, no consent prompt; `hermes hooks list|test|doctor`; ACP adapter; `hermes sessions export` to JSONL; HERMES_SAFE_MODE=1 skips hooks
- **Not established:** Installed copy is 0.21.1 (2026-09-07); latest is v1.0.8. Not confirmed: that every MCP tool call fires the hook, how soon messages are flushed to state.db mid-turn, and when runtime/active_sessions.json is written.
- **Sources:** [1](https://raw.githubusercontent.com/NousResearch/hermes-agent/main/agent/shell_hooks/wire.py), [2](https://raw.githubusercontent.com/NousResearch/hermes-agent/main/agent/shell_hooks/consent.py), [3](https://raw.githubusercontent.com/NousResearch/hermes-agent/main/apps/docs/content/en/user-guide/features/hooks.md), [4](https://raw.githubusercontent.com/NousResearch/hermes-agent/v0.21.1/agent/shell_hooks.py), [5](https://raw.githubusercontent.com/NousResearch/hermes-agent/v0.22.0/agent/shell_hooks.py), [6](https://raw.githubusercontent.com/NousResearch/hermes-agent/main/hermes_state_common.py), [7](https://raw.githubusercontent.com/NousResearch/hermes-agent/main/hermes_cli/active_sessions.py)

<a id="qoder"></a>
### Qoder CLI

Closed-source terminal coding agent. Its hooks follow Claude Code's format closely and can block or ask.

- **Hook:** Command hook on PreToolUse, Claude-shaped (http, prompt and agent handlers also exist)
- **Where it goes:** ~/.qoder/settings.json ($QODER_CONFIG_DIR moves it; the China edition uses ~/.qoder-cn). Project: .qoder/settings.json, .qoder/settings.local.json
- **Event:** PreToolUse
- **To block:** Exit 2, or hookSpecificOutput.permissionDecision "deny" (hookEventName is required in that object)
- **To ask:** permissionDecision "ask"
- **Covers:** Built-in tools, and MCP tools: direct ones by name, on-demand ones through a shared entry point that carries mcp_context
- **If the hook fails:** the call runs
- **Approval step:** Docs say to trust the project first in an interactive session
- **Sessions:** ~/.qoder/projects/&lt;processed-project-path>/&lt;session-id>.jsonl
- **Format:** JSONL, with state.json alongside
- **Also:** disableAllHooks and hooksConfig.enabled can switch hooks off; Hook command timeout defaults to 600s; SDK and stream-json output
- **Not established:** The session path is documented, but the record schema was not: that tool calls are in it rests on a third-party parser. Docs do not mention reading Claude settings; not confirmed in the code. Timeout effect, the version hooks arrived in, and a running signal were not found. The Qoder IDE was not checked.
- **Sources:** [1](https://docs.qoder.com/cli/hooks), [2](https://docs.qoder.com/cli/hooks-reference), [3](https://docs.qoder.com/cli/sessions), [4](https://unpkg.com/@qoder-ai/qodercli/bundle/qoder/hook-config/SKILL.md)

<a id="codebuddy"></a>
### CodeBuddy Code

Tencent's closed-source terminal coding agent. Its hooks closely follow Claude Code's and can block or ask.

- **Hook:** Command hook on PreToolUse, Claude-shaped (marked beta)
- **Where it goes:** ~/.codebuddy/settings.json ($CODEBUDDY_CONFIG_DIR moves it). Project: .codebuddy/settings.json, .codebuddy/settings.local.json
- **Event:** PreToolUse
- **To block:** Exit 2, or hookSpecificOutput.permissionDecision "deny"
- **To ask:** permissionDecision "ask"
- **Covers:** Tools matched by name, per the docs
- **If the hook fails:** the call runs
- **Since:** 1.16.0
- **Approval step:** Hooks are snapshotted at startup; edits made outside the app need review in /hooks, or a restart
- **Format:** Hook JSON on stdin; its transcript_path field points to the conversation file (JSONL according to the changelog)
- **Also:** OpenTelemetry traces: CODEBUDDY_CODE_ENABLE_TELEMETRY=1, OTEL_TRACES_EXPORTER, OTEL_EXPORTER_OTLP_ENDPOINT (http/protobuf only); disableAllHooks turns every hook off; Static permission rules: allow, ask, deny
- **Not established:** The on-disk transcript folder is not documented; take it from transcript_path. Docs do not mention reading ~/.claude, but this was not checked in the code. Fail mode is documented for other exit codes, not for timeouts (default 60s). No running signal found.
- **Sources:** [1](https://www.codebuddy.ai/docs/cli/hooks), [2](https://www.codebuddy.ai/docs/cli/settings), [3](https://www.codebuddy.ai/docs/cli/env-vars), [4](https://unpkg.com/@tencent-ai/codebuddy-code/CHANGELOG.md)

<a id="minimax-code"></a>
### MiniMax Code

MiniMax's open-source coding agent. Its Claude-shaped hooks can block or ask, but the file is ignored unless it says enabled.

- **Hook:** Command hook on PreToolUse, Claude-shaped
- **Where it goes:** ~/.minimax/hooks.json with top-level "enabled": true ($MINIMAX_DATA_DIR moves it; profiles use ~/.minimax-&lt;profile>). Project: &lt;repo>/.minimax/hooks.json
- **Event:** PreToolUse
- **To block:** Exit 2, or permissionDecision "deny"
- **To ask:** permissionDecision "ask"
- **Covers:** Built-in tools, reported under Claude Code names (Bash, Read, Write, Edit), and plugin MCP tools
- **If the hook fails:** the call runs
- **Approval step:** User file: set enabled to true. Project file: off until enabled locally
- **Sessions:** ~/.minimax/v2/sqlite/runtime-state.sqlite (runtime database; contents not checked)
- **Format:** Hook JSON on stdin
- **Also:** timeout must be 1-10 (seconds); a larger value makes the hook invalid; ~/.minimax-code is the installer folder, not the data folder; The hook's transcript_path is a temporary copy removed when the session ends; ACP and headless `mcode exec`
- **Not established:** Fail-open is read from the runner (a crash or timeout yields a diagnostic, no decision), not documented. The database path is the code's desktop default; whether the CLI uses it, and whether it holds tool calls, was not checked. readsClaudeSettings is false for the hook files read; plugins were not fully searched. First version with hooks and a running signal: unknown.
- **Sources:** [1](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/local-runtime-v2/src/service/hook-config/hook-config-files.ts), [2](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/local-runtime-v2/src/service/hook-config/hook-config-document.ts), [3](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/agent-modules/plugin-hooks/src/runner.ts), [4](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/agent-modules/plugin-hooks/src/parser.ts), [5](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/agent-tools/src/plugin-hooks/transcript.ts), [6](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/packages/local-runtime-v2/src/infra/db/client.ts), [7](https://github.com/MiniMax-AI/minimax-code/blob/HEAD/docs/hooks.md)

<a id="muse-code"></a>
### Muse Code

Meta's closed-source terminal coding agent. It has Claude-shaped hooks that can block or ask, but where it stores transcripts is not documented.

- **Hook:** Command hook on PreToolUse, Claude-shaped groups under a `hooks` key
- **Where it goes:** ~/.config/muse/settings.json (or $XDG_CONFIG_HOME/muse/settings.json), needs "schema_version": 1. Project: &lt;root>/.muse/hooks.json. Managed: the file named by managed_hooks_path
- **Event:** PreToolUse
- **To block:** Exit 0 with hookSpecificOutput.permissionDecision "deny", or exit 2 with the reason on stderr
- **To ask:** permissionDecision "ask" prompts under the default --approval-mode on-request. Third-party tests: headless `muse exec` waits forever, and `never` ignores it
- **Covers:** Built-in, subagent and plugin MCP tools. In one third-party live test 33 of 39 tool names were seen by hooks; write_todos ran without firing any hook, the others were not exercised
- **Approval step:** User and managed hooks: none documented. Project hooks: folder must be trusted. Plugin hooks: `muse plugins approve`. Hooks load at session start, so restart
- **Format:** PreToolUse/PostToolUse/PostToolUseFailure JSON on stdin; `muse export --session &lt;uuid> --out run.json` for a finished session
- **Also:** `muse exec --json` for headless runs; An OpenTelemetry route is described by SigNoz; exact settings not confirmed; A bare permissionDecision "allow" is rejected (third-party test): stay silent to allow; Hooks run with a cleared environment plus a small allowlist, so use absolute paths; A malformed user settings file fails validation and can stop Muse starting: edit with care
- **Not established:** Payload, ask behaviour and coverage come from third-party tests of 1.4.10, not Meta's docs. Looked for the session log path, what happens when a hook crashes or times out, the version hooks arrived in, and any running/lock file: not found. A session log exists (there is a --no-session-log flag), and transcript_path was null in `muse exec`.
- **Sources:** [1](https://dev.meta.ai/docs/muse-code/extending), [2](https://dev.meta.ai/docs/muse-code/configuration), [3](https://github.com/Dicklesworthstone/destructive_command_guard/issues/572), [4](https://github.com/Falconiere/toolu/blob/HEAD/docs/research/muse-tool-inventory.md), [5](https://signoz.io/docs/muse-code-monitoring/)

<a id="trae"></a>
### TRAE (ByteDance desktop app)

Has Claude-style PreToolUse command hooks that can deny or ask, and can import hooks from ~/.claude/settings.json when the user turns that on. Current chat transcripts appear to be encrypted, so a hook is the way to monitor too.

- **Hook:** Command hook with JSON on stdin and stdout, close to Claude Code's format
- **Where it goes:** ~/.trae/hooks.json (macOS and Linux; needs "version": 1); project .trae/hooks.json. Optional import: ~/.claude/settings.json, .claude/settings.json, .claude/settings.local.json.
- **Event:** PreToolUse
- **To block:** Exit code 2 (stderr goes to the model), or hookSpecificOutput.permissionDecision "deny"
- **To ask:** hookSpecificOutput.permissionDecision "ask" shows a confirmation dialog
- **Covers:** Documented tool list: Read, Write, Edit, Glob, Grep, LS, RunCommand, WebSearch, WebFetch, AskUserQuestion, Skill, and MCP as mcp__&lt;server>__&lt;tool>. The shell tool is RunCommand, not Bash, so a Claude matcher of "Bash" will not match.
- **If the hook fails:** the call runs
- **Since:** Unknown version; the hook documentation dates from June 2026
- **Approval step:** Hooks and the Claude import are switched on in TRAE's settings behind a security warning the user must accept. Whether a hooks.json written directly to disk runs without that is not stated.
- **Sessions:** Hooks: PreToolUse and PostToolUse carry tool_input and tool_response. Storage: ~/Library/Application Support/Trae/User/ and ~/.config/Trae/User/, in workspaceStorage/&lt;hash>/state.vscdb and globalStorage/state.vscdb.
- **Format:** Hook JSON; SQLite on disk, where a third-party reader handles only the legacy format and reports modern transcripts as encrypted
- **Running sessions:** Unknown. SessionStart, Stop and Notification hooks can supply it.
- **Also:** readsClaudeSettings is an opt-in: the 'Import Hook configuration in CLAUDE' switch. If it is on, Deckard's Claude hook already runs there, and also installing a TRAE hook would run it twice; The user can choose to run hooks inside TRAE's sandbox, which may stop a hook from reaching Deckard; Static rules in ~/.trae/permission/global.json (files, network, commands, MCP); TRAE CLI (TraeX) is separate: third-party docs give ~/.trae/cli/sessions/, Codex-style JSONL
- **Not established:** Behaviour on hook timeout (default 30 s) is not stated; the docs only call other exit codes non-blocking. Whether subagent calls and Agent Mode are covered, and whether the China edition (Trae CN) uses the same paths, are not stated.
- **Sources:** [1](https://docs.trae.ai/ide/hook-configuration-reference), [2](https://docs.trae.ai/ide/automate-actions-with-hooks), [3](https://docs.trae.ai/ide/permission-and-approval), [4](https://docs.trae.ai/ide/custom-global-permission-configuration-reference), [5](https://github.com/kenn-io/agentsview/blob/main/docs/configuration.md)

<a id="kiro-cli"></a>
### Kiro CLI (formerly Amazon Q Developer CLI)

User-level PreToolUse hooks can block and, from 3.4.0, ask. This covers the V3 harness only; headless runs still default to V2, which uses hooks inside agent profiles.

- **Hook:** Command hooks in standalone JSON files (V3) or in agent profiles (V2)
- **Where it goes:** ~/.kiro/hooks/\*.json (user, V3); &lt;project>/.kiro/hooks/\*.json; V2: hooks object with preToolUse in the agent profile
- **Event:** PreToolUse (preToolUse accepted from 2.x)
- **To block:** Exit 2 with stderr reason; from 3.4.0 also hookSpecificOutput.permissionDecision "deny" on exit 0.
- **To ask:** permissionDecision "ask" keeps the prompt (V3, 3.4.0+). Wording is 'keeps', so it may not add one where policy already allows.
- **Covers:** All tools; ids such as read_file, execute_bash, mcp_&lt;server>_&lt;tool>; matchers by tag or @mcp.
- **If the hook fails:** the call runs
- **Since:** Global V3 hooks: CLI 3.x; structured decision: 3.4.0
- **Approval step:** None found.
- **Sessions:** ~/.kiro/sessions/cli/&lt;id>.jsonl plus &lt;id>.json (third-party); official docs say only 'SQLite database in ~/.kiro/'
- **Format:** JSONL ({version, kind, data}) per third-party parser; docs say SQLite
- **Running sessions:** Not established.
- **Also:** Permission rules: ~/.kiro/settings/permissions.yaml; PermissionRequest hook (3.4.0+); kiro-cli acp; Payload keys match Claude's (hook_event_name, tool_name, tool_input, session_id, cwd), but the config file schema does not
- **Not established:** Transcript location is contradictory between the docs (SQLite) and a third-party parser (JSONL); V2 and V3 formats differ, and V3 sessions may share the IDE's sess_&lt;id> store. The listed repo is the old Amazon Q source; Kiro CLI itself was not found as open source.
- **Sources:** [1](https://kiro.dev/docs/hooks.md), [2](https://kiro.dev/docs/hooks/types.md), [3](https://kiro.dev/docs/hooks/actions.md), [4](https://kiro.dev/docs/cli/v3/hooks-migration.md), [5](https://kiro.dev/docs/cli/agent-harness.md), [6](https://kiro.dev/docs/cli/chat/session-management.md), [7](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/kiro.md)

<a id="kiro"></a>
### Kiro (IDE)

A PreToolUse command hook can block any tool call, and in the IDE any non-zero exit blocks. Documented hook files are per project; a user-level folder is documented for the CLI and only mentioned in passing for all surfaces.

- **Hook:** Command hooks in standalone JSON files
- **Where it goes:** &lt;project>/.kiro/hooks/\*.json; ~/.kiro/hooks/\*.json is documented for CLI V3, and one page says it reached all surfaces
- **Event:** PreToolUse
- **To block:** IDE: any non-zero exit blocks the tool call and sends stderr to the agent.
- **To ask:** Not documented for the IDE; permissionDecision "ask" is documented under the CLI tab (3.4.0+).
- **Covers:** All tools; matcher by id, tag (read, write, shell, web), @mcp, @&lt;server>.
- **If the hook fails:** the call is blocked
- **Since:** This format: IDE 1.0 (0.x used another format)
- **Approval step:** None found.
- **Sessions:** ~/.kiro/sessions/&lt;workspace-hash>/sess_&lt;id>/messages.jsonl plus session.json; older sessions in ~/Library/Application Support/Kiro/User/globalStorage/kiro.kiroagent (macOS) or ~/.config/Kiro/User/globalStorage/kiro.kiroagent (Linux)
- **Format:** JSONL events ({id, timestamp, payload}); older: JSON files
- **Running sessions:** Not established.
- **Also:** Permission rules: ~/.kiro/settings/permissions.yaml (deny, ask, allow, evaluate); PermissionRequest hook (IDE 1.4.236+); Schema differs from Claude's: {version:"v1", hooks:[{name, trigger, matcher, action:{type, command}}]}
- **Not established:** Closed source (the GitHub repo is for issues). Whether the IDE loads ~/.kiro/hooks is not settled: the hooks page credits only CLI V3. Session paths are third-party, and argument-level detail in tool_call events was not confirmed. IDE behaviour on hook timeout is not stated.
- **Sources:** [1](https://kiro.dev/docs/hooks.md), [2](https://kiro.dev/docs/hooks/actions.md), [3](https://kiro.dev/docs/hooks/types.md), [4](https://kiro.dev/docs/how-kiro-works.md), [5](https://kiro.dev/docs/permissions.md), [6](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/kiro.md)

<a id="codewhale"></a>
### Codewhale

A user-level command hook can allow, deny or force a prompt on every tool call of the root agent, and before/after hooks plus saved session JSON make calls visible. Sub-agent tool calls do not reach these hooks.

- **Hook:** command hook (own TOML format; `sh -c` on Unix)
- **Where it goes:** ~/.codewhale/config.toml ([hooks] enabled = true, then [[hooks.hooks]]); CODEWHALE_HOME moves it. Project: &lt;workspace>/.codewhale/hooks.toml
- **Event:** tool_call_before
- **To block:** Exit 2, or exit 0 with stdout {"decision":"deny","reason":"..."}. Input is in ENVIRONMENT VARIABLES, not stdin: DEEPSEEK_TOOL_NAME, DEEPSEEK_TOOL_ARGS (JSON preview capped at 10,000 bytes, so it can be cut), DEEPSEEK_TOOL_CALL_ID, DEEPSEEK_SESSION_ID, DEEPSEEK_WORKSPACE, DEEPSEEK_MODEL, DEEPSEEK_MODE
- **To ask:** stdout {"decision":"ask"} forces the approval card in Ask and Auto-Review; has no effect in Full Access; becomes a deny in `exec`
- **Covers:** All tools of the root agent: shell, files, MCP (conditions accept globs such as mcp__\*). Not sub-agent calls. Fires in the TUI and in Runtime API threads (desktop, web); `codewhale exec` only with --hooks; editor/ACP sessions only since 0.10.6; not in the app-server or workflow tool internals.
- **If the hook fails:** the call runs
- **Since:** 0.8.8 (event added); 0.8.58 (JSON decisions, 'Hooks v2'); 0.10.0 (exec --hooks); 0.10.6, 2026-12-21 (ACP)
- **Approval step:** None for the user's own config.toml. Project hooks need workspace trust plus /hooks approve &lt;digest>. Loaded at session start.
- **Sessions:** ~/.codewhale/sessions/&lt;id>.json (terminal sessions); ~/.codewhale/sessions/&lt;id>/approval_receipts.jsonl; Runtime threads: ~/.codewhale/tasks/runtime/{turns,items} and tasks/runtime/events/&lt;thread>.jsonl; legacy ~/.deepseek
- **Format:** JSON per session, JSONL for approvals and runtime events
- **Running sessions:** Not established by default. If [control_socket] enabled = true (off by default, Unix only), each running TUI session has &lt;sessions>/&lt;id>/control.sock and answers `status`. Hooks session_start/session_end/session_busy/session_idle also report state.
- **Also:** failMode is per hook: default continue_on_error = true lets the call through when the hook crashes or times out; continue_on_error = false denies it; tool_call_after hook (observer) fires after each tool result; subagent_spawn/subagent_complete hooks fire around sub-agents; ~/.codewhale/permissions.toml: static typed allow/ask/deny rules; deny rules also reach sub-agents and exec, so they fill the hook's sub-agent gap; [lifecycle_outbox] path/webhook_url: opt-in JSONL or webhook of session, turn and sub-agent events, without tool arguments; Runtime API: GET /v1/threads/{id}/events (SSE), started by `codewhale web` or `codewhale app-server --http`; bearer-protected; `codewhale exec --output-format stream-json`; `codewhale serve --acp`; `codewhale receipts --format json`; managed config via CODEWHALE_MANAGED_CONFIG_PATH
- **Not established:** Session JSON is written as a durable snapshot when a turn completes, so it is not live within a turn; use hooks for that. No OpenTelemetry export found by searching docs/\*.md and config.example.toml. No pid file looked up beyond the control socket.
- **Sources:** [1](https://github.com/codewhale-hq/Codewhale/blob/main/docs/HOOKS.md), [2](https://github.com/codewhale-hq/Codewhale/blob/main/docs/CONFIGURATION.md), [3](https://github.com/codewhale-hq/Codewhale/blob/main/docs/RECEIPTS.md), [4](https://github.com/codewhale-hq/Codewhale/blob/main/docs/ARCHITECTURE.md), [5](https://github.com/codewhale-hq/Codewhale/blob/main/docs/RUNTIME_API.md), [6](https://github.com/codewhale-hq/Codewhale/blob/main/docs/ACP.md), [7](https://github.com/codewhale-hq/Codewhale/blob/main/CHANGELOG.md), [8](https://github.com/codewhale-hq/Codewhale/blob/main/docs/CHANGELOG_ARCHIVE.md)

<a id="deepseek-harness"></a>
### DeepSeek Harness (dsh)

DeepSeek's open-source agent harness, in developer preview. Command hooks exist only through an experimental plugin that must be added to each profile.

- **Hook:** Opt-in experimental plugin @deepseek-ai/dsh-hooks-claude-code (runs Claude-format command hooks), or a native plugin on the tools/pre-execute waterfall
- **Where it goes:** Plugin mounted in a profile under $DSH_HOME/profiles/&lt;profile>/ (default ~/.dsh), with configPath pointing at a Claude-format hooks.json or settings file
- **Event:** PreToolUse (native: tools/pre-execute)
- **To block:** Exit 2 with stderr, or permissionDecision "deny"
- **To ask:** permissionDecision "ask" (Claude bridge only, not the Codex bridge); denied if nobody can answer
- **Covers:** Every tool that goes through ctx.tools.execute(), in profiles where the plugin is mounted
- **If the hook fails:** the call runs
- **Approval step:** User must add the plugin to each profile: `dsh plugin --profile &lt;name> add &lt;pkg>`. Config is read once at startup
- **Sessions:** ~/.dsh/sessions/--&lt;normalized-cwd>--/&lt;encoded-id>/session.vN.jsonl.zstd (highest N is current; $DSH_HOME moves it)
- **Format:** Zstandard-compressed JSONL by default (.jsonl if compression is 'none'); tool/call is logged before execution, then tool/result
- **Also:** Web UI from `dsh web` at http://127.0.0.1:3080; Headless, ACP and SDK profiles; hook/invoked and hook/result are also recorded in the session log
- **Not established:** Guard is full only after the plugin is installed; nothing blocks out of the box. The sessions root comes from the shared base bundle; sdk-minimal was not checked. No running/lock signal looked up successfully. The version the hook plugin arrived in is unknown.
- **Sources:** [1](https://github.com/deepseek-ai/deepseek-harness/blob/HEAD/packages/experimental/hooks-claude-code/README.md), [2](https://github.com/deepseek-ai/deepseek-harness/blob/HEAD/packages/experimental/hook-protocol/README.md), [3](https://github.com/deepseek-ai/deepseek-harness/blob/HEAD/docs/tool-execution-pipeline.md), [4](https://github.com/deepseek-ai/deepseek-harness/blob/HEAD/packages/session/session-persistence-jsonl/README.md), [5](https://github.com/deepseek-ai/deepseek-harness/blob/HEAD/packages/bundle/base/cordis.patch.yml)

<a id="factory-droid"></a>
### Factory Droid

PreToolUse hooks use nearly Claude Code's format and can block any tool call. But 'ask' only falls back to normal permissions, so it does not guarantee a prompt. Sessions are local JSONL.

- **Hook:** Command hooks (stdin JSON, stdout JSON)
- **Where it goes:** ~/.factory/hooks.json (event names at top level) or the hooks key of ~/.factory/settings.json / settings.local.json; .factory/ in the project
- **Event:** PreToolUse
- **To block:** Exit 2 with stderr reason, or hookSpecificOutput.permissionDecision "deny" (older decision "block" also read).
- **To ask:** permissionDecision "ask" means 'normal permissions apply': at a high autonomy level the call can still run without a prompt.
- **Covers:** All tools: Execute, Read, Edit, Create, ApplyPatch, Task, MCP (&lt;server>___&lt;tool>) and others. Tool calls inside Task subagents run in their own session.
- **If the hook fails:** the call runs
- **Approval step:** None found for user hooks.
- **Sessions:** ~/.factory/sessions/&lt;subdir>/\*.jsonl (third-party); hook input gives transcript_path
- **Format:** JSONL
- **Running sessions:** Not established.
- **Also:** onFailure: "block" makes a hook fail closed; Claude matcher names (Bash, Write) are accepted, but the payload reports Droid names (Execute, Create), so a script checking tool_name == "Bash" misses; Hooks in hooks.json replace the same event in settings.json in that directory; OpenTelemetry export (metrics by default; spans per tool call with telemetry.format genai); Older releases offered an interactive import of Claude Code hooks; allowManagedHooksOnly can disable user hooks
- **Not established:** Closed source. The docs' hook example shows a transcript under ~/.factory/projects/.../session.jsonl while the third-party parser reads ~/.factory/sessions; use transcript_path rather than either. Tool-call detail in the JSONL was not checked against a sample. 'Since' version not pinned.
- **Sources:** [1](https://docs.factory.ai/reference/hooks-reference.md), [2](https://docs.factory.com/harness/hooks.md), [3](https://docs.factory.com/enterprise/telemetry/index.md), [4](https://docs.factory.com/changelog/release-notes.md), [5](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/droid.md)

<a id="goose"></a>
### goose

A PreToolUse command hook, installed as a small plugin folder, can block any tool call but cannot ask. Sessions are in a local SQLite database.

- **Hook:** Command hooks in Open Plugins format (stdin JSON)
- **Where it goes:** ~/.agents/plugins/&lt;plugin>/plugin.json plus ~/.agents/plugins/&lt;plugin>/hooks/hooks.json (user, macOS and Linux); &lt;project>/.agents/plugins/&lt;plugin>/
- **Event:** PreToolUse
- **To block:** Exit 2 with reason on stderr, or {"decision":"block","reason":...} on stdout.
- **To ask:** Not supported; only allow or block.
- **Covers:** Every goose tool call including extensions (MCP). Calls run externally by a provider are skipped (was_executed_externally).
- **If the hook fails:** the call runs
- **Since:** Hooks merged 2026-05-11, announced 2026-05-14
- **Approval step:** None; plugins on disk load automatically unless in disabledPlugins.
- **Sessions:** ~/.local/share/goose/sessions/sessions.db (macOS and Linux)
- **Format:** SQLite; messages.content_json holds tool requests and responses (JSONL before 1.10.0)
- **Running sessions:** Not established.
- **Also:** on_failure: "block" makes PreToolUse fail closed; Payload uses "event" rather than hook_event_name, and working_dir rather than cwd; Strict stdout: any unrecognised output counts as no decision; PreToolUseResult, PostToolUse and PostToolUseFailure events with a stable tool_call_id; OpenTelemetry (otel module in source); ~/.agents/plugins is a shared cross-tool location, so other agents may load the same plugin
- **Not established:** First release number with hooks not confirmed. With agent-CLI providers (e.g. Claude Code inside goose), calls bypass goose hooks; the inner agent's own hooks would apply, which was not tested.
- **Sources:** [1](https://raw.githubusercontent.com/aaif-goose/goose/main/documentation/docs/guides/context-engineering/hooks.md), [2](https://raw.githubusercontent.com/aaif-goose/goose/main/crates/goose/src/hooks/mod.rs), [3](https://raw.githubusercontent.com/aaif-goose/goose/main/crates/goose/src/agents/state_machine/tool_hooks.rs), [4](https://raw.githubusercontent.com/aaif-goose/goose/main/crates/goose/src/session/session_manager.rs), [5](https://raw.githubusercontent.com/aaif-goose/goose/main/documentation/docs/guides/logs.md)

<a id="crush"></a>
### Crush

A PreToolUse command hook, largely Claude-compatible, can block any tool call including subagents'. It cannot force a prompt. Each project has its own SQLite database.

- **Hook:** Command hooks (stdin JSON, stdout JSON) run in Crush's embedded shell
- **Where it goes:** ~/.config/crush/crush.json (hooks.PreToolUse) or ~/.config/crush/crushrc (hook add ...); project crush.json/.crush.json/crushrc/.crushrc. CRUSH_GLOBAL_CONFIG overrides
- **Event:** PreToolUse
- **To block:** Exit 2 with stderr reason; {"decision":"deny"}; or Claude's hookSpecificOutput.permissionDecision "deny". Exit 49 halts the turn.
- **To ask:** Not supported: any value other than allow/deny is 'no opinion', so the normal prompt applies, and none in YOLO mode.
- **Covers:** Every tool, MCP (mcp__&lt;server>__&lt;tool>) and subagent tools.
- **If the hook fails:** the call runs
- **Since:** PreToolUse merged 2026-04-26
- **Approval step:** None found.
- **Sessions:** &lt;project>/.crush/crush.db; project list in ~/.local/share/crush/projects.json
- **Format:** SQLite: sessions (parent_session_id) and messages (parts JSON)
- **Running sessions:** crush.lock beside crush.db records pid, version, started_at and server address when the data-dir lock is taken (locking is opt-in in code).
- **Also:** on_error: "deny" makes PreToolUse fail closed; Config entries are flat ({matcher, command}), not Claude's nested hooks array; tool names are lower case (bash, edit); PostToolUse, PermissionRequest, PermissionResult, SessionStart/End observe events; Client/server mode
- **Not established:** The projects.json registry path is from a third-party parser. A project can move its data directory by option. First release tag with hooks is not certain.
- **Sources:** [1](https://raw.githubusercontent.com/charmbracelet/crush/main/docs/integrations/hooks/index.md), [2](https://raw.githubusercontent.com/charmbracelet/crush/main/docs/integrations/hooks/02-execution.md), [3](https://raw.githubusercontent.com/charmbracelet/crush/main/docs/integrations/hooks/05-reference.md), [4](https://raw.githubusercontent.com/charmbracelet/crush/main/internal/hooks/input.go), [5](https://raw.githubusercontent.com/charmbracelet/crush/main/internal/agent/hooked_tool.go), [6](https://raw.githubusercontent.com/charmbracelet/crush/main/internal/db/datadirlock.go), [7](https://raw.githubusercontent.com/charmbracelet/crush/main/internal/config/load.go), [8](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/crush.md)

<a id="kimi-code"></a>
### Kimi Code

Moonshot's open-source terminal coding agent. It replaces the archived Python kimi-cli, and both have Claude-like hooks that can block but not ask.

- **Hook:** Command hook, [[hooks]] in TOML
- **Where it goes:** ~/.kimi-code/config.toml ($KIMI_CODE_HOME moves it). Legacy kimi-cli: ~/.kimi/config.toml
- **Event:** PreToolUse
- **To block:** Exit 2 with stderr, or exit 0 with hookSpecificOutput.permissionDecision "deny"
- **Covers:** Tools matched by name with a regex, before the permission check. MCP coverage is implied by the matcher, not confirmed
- **If the hook fails:** the call runs
- **Since:** Present by 0.6.0 (2026-05-29); first version unknown
- **Approval step:** None. No project-level hook file. Edits hot-reload in running sessions since 2.10.0
- **Sessions:** ~/.kimi-code/sessions/&lt;workspaceId>/&lt;sessionId>/agents/main/wire.jsonl (subagents: agents/agent-0/wire.jsonl). Legacy: ~/.kimi/sessions/&lt;md5 of workdir>/&lt;session-id>/wire.jsonl
- **Format:** JSONL record of the agent's full communication; state.json beside it; index at ~/.kimi-code/session_index.jsonl
- **Running sessions:** Cross-process occupancy locks in ~/.kimi-code/locks/sessions/
- **Also:** Only event, matcher, command and timeout are allowed in a [[hooks]] entry: any extra field stops the config loading; timeout is 1-600s, default 30; Static [[permission.rules]] and managed policy (/etc/kimi/code/, /Library/Application Support/Kimi/Code/); ACP (`kimi acp`), `kimi web`, `kimi export`
- **Not established:** kimi-cli was archived in September 2026; its hooks were marked beta. The two use different folders, so detect which one is installed. No ask output in the hook runner.
- **Sources:** [1](https://github.com/MoonshotAI/kimi-code/blob/HEAD/docs/en/customization/hooks.md), [2](https://github.com/MoonshotAI/kimi-code/blob/HEAD/docs/en/configuration/data-locations.md), [3](https://github.com/MoonshotAI/kimi-code/blob/HEAD/packages/agent-core-v2/src/features/externalHooks/internal/runHook.ts), [4](https://github.com/MoonshotAI/kimi-cli)

<a id="mistral-vibe"></a>
### Mistral Vibe

Mistral's open-source terminal coding agent. It has its own hook protocol that can deny a call but not ask.

- **Hook:** Command hook, [[hooks]] with type = "pre_tool" (TOML)
- **Where it goes:** ~/.vibe/hooks.toml ($VIBE_HOME moves it). Project: .vibe/hooks.toml. Managed (3.2.4+): /etc/mistral-vibe/hooks.toml, /Library/Application Support/MistralVibe/hooks.toml
- **Event:** pre_tool
- **To block:** Exit 0 and print {"decision":"deny","reason":"..."}. Exit 2 is NOT a block: any non-zero exit counts as a hook failure
- **Covers:** Tool calls by qualified name (e.g. file_system.bash); skill tool since 2.25.5, subagent calls since 3.0.2
- **If the hook fails:** the call runs
- **Since:** 2.15.0 experimental as before_tool (2026-06-12); stable as pre_tool in 2.21.0 (2026-07-17)
- **Approval step:** None for the user file; project file needs a trusted folder
- **Sessions:** ~/.vibe/logs/session/ (one folder per session; session_logging.save_dir moves it)
- **Format:** Legacy 2.x: meta.json + messages.jsonl. Current unified store: manifest, checkpoint, chunks and journal, plus tool-calls.jsonl
- **Also:** Set strict = true on the hook to fail closed (default timeout 60s); enable_otel and otel_endpoint in config.toml export traces, only on the experimental runtime; ACP, and `vibe -p` for headless use; The built-in /vibe:import skill can import other agents' hooks when the user runs it
- **Not established:** No ask output found in the hook models. The unified session format is internal and changing, so a pre_tool/post_tool hook is the steadier way to monitor. Processes hold a session lease, but its file location was not established. MCP coverage follows from tool-name matching and was not tested.
- **Sources:** [1](https://github.com/mistralai/mistral-vibe/blob/HEAD/vibe/core/hooks/config.py), [2](https://github.com/mistralai/mistral-vibe/blob/HEAD/vibe/core/hooks/models.py), [3](https://github.com/mistralai/mistral-vibe/blob/HEAD/vibe/app_server/_hook_runner.py), [4](https://github.com/mistralai/mistral-vibe/blob/HEAD/vibe/core/paths/_vibe_home.py), [5](https://github.com/mistralai/mistral-vibe/blob/HEAD/docs/adr/0006-local-sessions.md), [6](https://github.com/mistralai/mistral-vibe/blob/HEAD/CHANGELOG.md)

<a id="augment"></a>
### Augment (VS Code / JetBrains extension + Auggie CLI)

Claude-style PreToolUse command hooks in ~/.augment/settings.json, honoured by the CLI, VS Code and IntelliJ. A hook can block but not yet ask. Session files are local for the CLI.

- **Hook:** Command hook in settings.json, same nested shape as Claude Code
- **Where it goes:** ~/.augment/settings.json (CLI, VS Code, IntelliJ); /etc/augment/settings.json (system, same surfaces, cannot be overridden); project .augment/settings.json and settings.local.json (CLI only)
- **Event:** PreToolUse
- **To block:** Exit code 2 (stderr goes to the agent), or JSON hookSpecificOutput.permissionDecision "deny"
- **To ask:** Not from a hook: the docs say only "deny" is supported so far. CLI only: static toolPermissions rules of type ask-user.
- **Covers:** Shell, file and MCP tools, including subagents' calls. Omit the matcher or use ".\*" to include MCP; other patterns need the mcp: prefix. Tool names are lower case (bash, read, edit, write) in Auggie 1.x; 0.x used launch-process, view, str-replace-editor, save-file. MCP names are &lt;tool>_&lt;server>.
- **If the hook fails:** the call runs
- **Since:** Unknown; the docs describe Auggie 1.x (prerelease) with separate 0.x pages
- **Approval step:** None described for user-level hooks
- **Sessions:** CLI: ~/.augment/sessions/&lt;sessionId>.json (third-party parser, 0.x format). A PostToolUse hook is the more dependable source.
- **Format:** JSON with chatHistory; the 1.x CLI exports sessions as JSONL
- **Running sessions:** Unknown. SessionStart, Stop and SessionEnd hooks can supply it.
- **Also:** Hook timeout is in milliseconds (default 60000), not seconds as in Claude Code; CLI permission rules can call a script or webhook (script-policy, webhook-policy); not enforced in the extension; auggie session list --json, --print --mode json, --acp, TypeScript and Python SDKs; OpenTelemetry export is documented only for Cosmos cloud sessions
- **Not established:** Closed source. Which tool names the VS Code extension sends to hooks, and where the extension keeps its chats, are not documented. The 1.x session directory and whether tool arguments are in it were not confirmed.
- **Sources:** [1](https://docs.augmentcode.com/cli/hooks.md), [2](https://docs.augmentcode.com/cli/permissions.md), [3](https://docs.augmentcode.com/cli/reference.md), [4](https://unpkg.com/@augmentcode/auggie@1.2.0/CHANGELOG.md), [5](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/augment.rs)

<a id="openhands"></a>
### OpenHands (Agent Canvas; older OpenHands CLI)

A user-level hooks.json with a PreToolUse event can block, but cannot ask yet. Conversations are stored as one JSON file per event.

- **Hook:** Command hook (also LLM prompt and agent hooks) in the OpenHands SDK
- **Where it goes:** ~/.openhands/hooks.json (OH_PERSISTENCE_DIR moves it) and &lt;project>/.openhands/hooks.json. Accepts both {"hooks":{"PreToolUse":[...]}} and {"PreToolUse":[...]}
- **Event:** PreToolUse; stdin {event_type:'PreToolUse', tool_name, tool_input, session_id, working_dir, metadata}. The key is event_type, not hook_event_name; working_dir, not cwd.
- **To block:** Exit 2, or {"decision":"deny","reason":...}, or {"continue":false}
- **To ask:** Not supported: source has '# ASK = "ask" # Future'. Claude's hookSpecificOutput.permissionDecision is not parsed, so an 'ask' reply lets the call run.
- **Covers:** OpenHands' own tools (shell tool is 'terminal'); matcher '\*' covers all. If Agent Canvas runs Claude Code, Codex or another agent over ACP, that agent's own hooks apply instead.
- **If the hook fails:** the call runs
- **Approval step:** None found
- **Sessions:** Agent Canvas: ~/.openhands/agent-canvas/conversations/&lt;id>/; old CLI: ~/.openhands/conversations/&lt;id>/. Files: base_state.json and events/event-&lt;number>-&lt;id>.json
- **Format:** One JSON file per event
- **Running sessions:** Agent Canvas serves http://localhost:8000 with the agent server on port 18000; no per-session lock established
- **Also:** Agent server REST/WebSocket API and TypeScript client; The CLI reads only the first hooks.json found (project before user); the agent server merges both; PreToolUse hooks can run sandboxed: with the Docker install, hooks and logs are inside the container, out of Deckard's reach; The OpenHands-CLI repo says it is no longer actively maintained
- **Not established:** First version with user-level hooks not pinned. The exact folder name of a conversation inside the conversations directory and MCP coverage were not traced in code.
- **Sources:** [1](https://raw.githubusercontent.com/OpenHands/software-agent-sdk/main/openhands-sdk/openhands/sdk/hooks/executor.py), [2](https://raw.githubusercontent.com/OpenHands/software-agent-sdk/main/openhands-sdk/openhands/sdk/hooks/types.py), [3](https://raw.githubusercontent.com/OpenHands/software-agent-sdk/main/openhands-sdk/openhands/sdk/hooks/config.py), [4](https://raw.githubusercontent.com/OpenHands/software-agent-sdk/main/openhands-agent-server/openhands/agent_server/hooks_service.py), [5](https://raw.githubusercontent.com/OpenHands/software-agent-sdk/main/openhands-sdk/openhands/sdk/conversation/persistence_const.py), [6](https://raw.githubusercontent.com/OpenHands/OpenHands/main/config/defaults.json), [7](https://raw.githubusercontent.com/OpenHands/OpenHands-CLI/main/openhands_cli/locations.py), [8](https://raw.githubusercontent.com/OpenHands/OpenHands-CLI/main/README.md)

<a id="mastracode"></a>
### Mastra Code

Mastra's open-source terminal coding agent. Its own hook file can block tool calls but not ask, and it runs without approval prompts by default.

- **Hook:** Command hook on PreToolUse, in a flat format of its own
- **Where it goes:** ~/.mastracode/hooks.json. Project: .mastracode/hooks.json
- **Event:** PreToolUse
- **To block:** Exit 2, with the reason on stderr or as JSON `reason` on stdout. The docs also show {"decision":"block"}, but the executor blocks only on exit 2
- **Covers:** Tools matched by matcher.tool_name, including calls made inside `execute` programs. MCP coverage not confirmed
- **If the hook fails:** the call runs
- **Approval step:** None for the global file; project file needs workspace trust or --trust-workspace
- **Sessions:** ~/.local/share/mastracode/mastra.db (Linux), ~/Library/Application Support/mastracode/mastra.db (macOS); $MASTRA_APP_DATA_DIR and $MASTRA_DB_PATH move it
- **Format:** LibSQL/SQLite holding threads and messages; observability.duckdb beside it
- **Also:** Hook timeout is in milliseconds (default 10000); Headless --output json or jsonl; PostToolUse hooks give a live feed without reading the database; --permission-mode and permission categories
- **Not established:** The database schema was not read, so whether tool arguments can be read from it is unconfirmed. Storage can also be a remote LibSQL or Postgres. A lock exists in the app data folder but its name was not established. The version hooks arrived in is unknown.
- **Sources:** [1](https://github.com/mastra-ai/mastra/blob/HEAD/mastracode/sdk/src/hooks/config.ts), [2](https://github.com/mastra-ai/mastra/blob/HEAD/mastracode/sdk/src/hooks/executor.ts), [3](https://github.com/mastra-ai/mastra/blob/HEAD/mastracode/sdk/src/hooks/types.ts), [4](https://github.com/mastra-ai/mastra/blob/HEAD/mastracode/sdk/src/utils/project.ts), [5](https://github.com/mastra-ai/mastra/blob/HEAD/docs/src/mastra-code/configuration.mdx)

<a id="command-code"></a>
### Command Code

Closed-source terminal coding agent. Its command hooks cover only shell, read, write and edit; in-process mods can block any tool.

- **Hook:** Command hook on PreToolUse, Claude-shaped. Broader: a mod (beta) with beforeToolCall
- **Where it goes:** ~/.commandcode/settings.json. Project: .commandcode/settings.json
- **Event:** PreToolUse
- **To block:** Exit 2, or permissionDecision "deny". Mod: return {block:true}
- **Covers:** Documented for shell, read, write and edit only, including in subagents; skipped in plan mode. Mods see all tools
- **If the hook fails:** the call runs
- **Approval step:** None for user hooks; project hooks need folder trust (--trust when headless)
- **Sessions:** ~/.commandcode/projects/&lt;slug of cwd>/&lt;sessionId>.jsonl
- **Format:** JSONL, with &lt;sessionId>.meta.json beside it
- **Also:** matcher tests the display name (shell, read, write, edit), while tool_name is shell_command, read_file, write_file or edit_file; Hook timeout defaults to 30s, max 600s; `cmd acp`, `cmd -p`, `--rpc`; `/import claude` copies settings when the user runs it
- **Not established:** The transcript folder was read from the published bundle, not the docs, and the record schema was not checked. No ask in hooks. MCP tools are not on the supported list. A text search of the bundle found no reference to Claude's settings file, which is not proof. No running signal found.
- **Sources:** [1](https://commandcode.ai/docs/hooks), [2](https://unpkg.com/command-code/dist/bundled/command-code-knowledge/reference/hooks.md), [3](https://unpkg.com/command-code/dist/bundled/mod-builder/reference/hooks-and-events.md), [4](https://unpkg.com/command-code/dist/cli.mjs)

<a id="letta"></a>
### Letta Code

Letta's open-source coding agent with long-term memory. Its command hooks can block but are deprecated in favour of JavaScript mods, which can also ask.

- **Hook:** Command hook on PreToolUse (deprecated), or a trusted mod calling letta.permissions.register
- **Where it goes:** Hooks: ~/.letta/settings.json ($LETTA_CONFIG_DIR moves it); project .letta/settings.json, .letta/settings.local.json. Mods: ~/.letta/mods/\*.ts
- **Event:** PreToolUse (mods: a permission check)
- **To block:** Hook: exit 2 with stderr; permissionDecision is ignored. Mod: return {decision:"deny",reason}
- **To ask:** Mods only: {decision:"ask"}
- **Covers:** Tools executed by the client: built-in, mod and external tools
- **If the hook fails:** the call runs
- **Approval step:** None seen for user hooks
- **Sessions:** ~/.letta/transcripts/&lt;agentId>/&lt;conversationId>/transcript.jsonl; with the local backend also ~/.letta/lc-local-backend/conversations/&lt;key>/messages.jsonl
- **Format:** JSONL; entries include tool_call with argsText
- **Also:** Hook stdin differs from Claude: event_type and working_directory, not hook_event_name and cwd; Hook timeout is in milliseconds (default 60000); Mod events tool_start and tool_end can be used for monitoring
- **Not established:** The transcript files are written for Letta's reflection feature; when they are written was not verified. By default conversations live in Letta's cloud. The mod failure mode, the version hooks arrived in, and a running signal were not established.
- **Sources:** [1](https://github.com/letta-ai/letta-code/blob/HEAD/src/hooks/executor.ts), [2](https://github.com/letta-ai/letta-code/blob/HEAD/src/hooks/loader.ts), [3](https://github.com/letta-ai/letta-code/blob/HEAD/src/hooks/types.ts), [4](https://github.com/letta-ai/letta-code/blob/HEAD/src/utils/transcript-paths.ts), [5](https://github.com/letta-ai/letta-code/blob/HEAD/src/utils/local-backend-paths.ts), [6](https://github.com/letta-ai/letta-code/blob/HEAD/src/skills/builtin/letta/creating-mods/SKILL.md), [7](https://github.com/letta-ai/letta-code/blob/HEAD/src/skills/builtin/letta/creating-mods/references/permissions.md), [8](https://docs.letta.com/letta-code/hooks)

<a id="reasonix"></a>
### Reasonix

A PreToolUse command hook in ~/.reasonix/settings.json can block every tool call, sub-agents included, but cannot ask. The project was archived on 2026-11-12, so nothing will change or be fixed.

- **Hook:** command hook (JSON on stdin)
- **Where it goes:** ~/.reasonix/settings.json on macOS and Linux (REASONIX_HOME moves it). Project: &lt;root>/.reasonix/settings.json
- **Event:** PreToolUse
- **To block:** Exit 2, reason on stderr. stdin is one JSON line: event, sessionId, cwd, toolName, toolArgs. JSON permissionDecision 'deny' is honored only for hooks that come from an installed Claude-format plugin package, not for settings.json hooks.
- **To ask:** None: docs state native hooks cannot answer or raise an approval prompt
- **Covers:** All tools: shell, files, MCP (named mcp__&lt;server>__&lt;tool>), in the main agent and every sub-agent. No hooks load in the read-only observe posture.
- **If the hook fails:** the call runs
- **Since:** v1.8.1 introduced ~/.reasonix as the home; the version that added hooks was not looked up
- **Approval step:** None for the global file; project hooks need `reasonix trust`
- **Sessions:** &lt;state root>/projects/&lt;workspace slug>/sessions/ and &lt;state root>/sessions/ (state root = ~/.reasonix): &lt;name>.jsonl with &lt;name>.events.jsonl
- **Format:** JSONL checkpoint plus JSONL event log
- **Running sessions:** &lt;session>.jsonl.lease.json (writer_id, pid, hostname, acquired_at) beside a held &lt;session>.jsonl.lease.lock
- **Also:** failMode detail: exit 1 or 127 lets the call through; a timeout (default 5000 ms, settable) blocks. The source also blocks when the process cannot be started, though docs/GUIDE.md says it does not; Same event name as Claude Code, but a flat entry (match, command, timeout in ms) and other stdin names (toolName/toolArgs), so Deckard's hook needs a translation layer; A plugin package with .claude/settings.json hooks gets Claude's own payload; the user's ~/.claude/settings.json is explicitly not read for hooks; [observability.otlp] in config.toml exports one trace per turn with tool names, never arguments or paths; [permissions] deny rules such as Bash(git push\*); `--output-format stream-json`; `reasonix acp`; PostToolUse, SubagentStart/Stop, SessionStart/End hooks
- **Not established:** How soon a tool call lands in the event log during a turn was not measured.
- **Sources:** [1](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/README.md), [2](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/docs/GUIDE.md), [3](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/docs/CONFIG_PATHS.md), [4](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/internal/ext/hook/hook.go), [5](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/internal/ext/hook/unevaluable.go), [6](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/internal/contract/config/paths.go), [7](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/internal/state/store/session.go), [8](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/internal/state/sessionstore/session_lease.go), [9](https://github.com/esengine/DeepSeek-Reasonix/blob/studio/docs/ACP.md)

<a id="pi"></a>
### Pi coding agent

No command hook, but a small TypeScript extension dropped in a user folder sees, blocks or confirms every tool call. Sessions are plain JSONL with tool calls and results.

- **Hook:** TypeScript/JavaScript extension running inside the Pi process; it can spawn an external command such as hook.py
- **Where it goes:** ~/.pi/agent/extensions/\*.ts or \*.js, or ~/.pi/agent/extensions/&lt;name>/index.ts
- **Event:** pi.on('tool_call', (event, ctx) => ...) with event.toolName, event.toolCallId, event.input
- **To block:** return {block: true, reason: '...'}
- **To ask:** await ctx.ui.confirm(title, message), then return block if refused. Check ctx.hasUI: print/JSON modes have no dialogs.
- **Covers:** All tools: read, bash, edit, write, custom tools, MCP tools and calls made from codemode scripts (these carry parentToolCallId). The user's own ! commands are a separate user_bash event.
- **If the hook fails:** the call is blocked
- **Since:** Blocking tool_call hooks since 0.18.0 (2025-12-10); the present extensions form since 0.35.0 (2026-01-05)
- **Approval step:** None for the user-level folder. Project .pi/extensions load only after the project is trusted. Loaded at start or with /reload.
- **Sessions:** ~/.pi/agent/sessions/--&lt;cwd with slashes as dashes>--/&lt;timestamp>_&lt;session-id>.jsonl
- **Format:** JSONL, version 3 header line then tree entries; toolCall blocks in assistant messages, separate toolResult messages
- **Running sessions:** No lock or pid file documented. Use the process name pi, or have the extension report session_start, agent_start, agent_end and session_shutdown.
- **Also:** Pi has no built-in approval prompts or permission rules, so an extension is the only guard; `pi --mode json` event stream and `--mode rpc`; PI_CODING_AGENT_SESSION_DIR, --session-dir or the sessionDir setting move the logs; Extension events tool_execution_start/end and tool_result for monitoring
- **Not established:** Read from the docs bundled with the installed 1.10.0. An error thrown in the handler blocks, but a spawned hook.py that fails is only closed if the extension codes it so. No liveness file found in the docs; source not searched for one.
- **Sources:** [1](https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/docs/extensions.md), [2](https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/docs/session-format.md), [3](https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/docs/mcp.md), [4](https://raw.githubusercontent.com/earendil-works/pi/main/packages/coding-agent/docs/security.md), file:///usr/lib/pi-coding-agent/docs/extensions.md (installed, v1.10.0)

<a id="opencode"></a>
### OpenCode

A JavaScript/TypeScript plugin can block any tool call, and a permission hook can force a prompt. There is no command hook, so Deckard would ship a small plugin file that calls its script. V1 and V2 need different plugin code.

- **Hook:** In-process JS/TS plugin
- **Where it goes:** ~/.config/opencode/plugins/ (auto-discovered; $XDG_CONFIG_HOME honoured) or the plugins array in ~/.config/opencode/opencode.jsonc; .opencode/plugins/ (project)
- **Event:** V2: ctx.tool.hook("execute.before") and ctx.permission.hook("evaluate"). V1: "tool.execute.before" and "permission.ask"
- **To block:** Throw an Error in execute.before, or set event.effect = "deny" in the evaluate hook.
- **To ask:** Set event.effect = "ask" (with event.message) in the V2 evaluate hook. It runs for allow and ask decisions; a configured deny is final.
- **Covers:** execute.before runs in the shared tool path, including Code Mode nested calls.
- **Since:** V2 API: 2.x. One file can export both V1 and V2 forms from 1.18.29.
- **Approval step:** None found for global server plugins. (Project GUI plugins need approval.)
- **Sessions:** ~/.local/share/opencode/opencode.db (macOS and Linux; $XDG_DATA_HOME honoured)
- **Format:** SQLite: session_v2 and session_message (JSON in data) in 2.x; frozen session/message/part tables from 1.x
- **Running sessions:** The managed background service writes service.json (pid, url, password) in ~/.local/state/opencode/; that shows the server is up, not which session is busy.
- **Also:** Local HTTP server with SDK and event subscription; Permission rules allow/ask/deny in opencode.jsonc (V2 key: permissions); opencode acp; Plugin event.subscribe() can stream activity to Deckard
- **Not established:** Database file name and the 1.x/2.x table split come from a third-party parser; the data directory and tables were checked in source. What happens when a plugin fails to load was not established (presumably calls proceed), so failMode is null. MCP coverage of execute.before was not tested. readsClaudeSettings is false because no such hook source is documented, not because docs deny it.
- **Sources:** [1](https://opencode.ai/docs/plugins.md), [2](https://raw.githubusercontent.com/anomalyco/opencode/dev/services/site/src/docs/content/build/plugins/server.mdx), [3](https://raw.githubusercontent.com/anomalyco/opencode/dev/services/site/src/docs/content/build/plugins/migrate-v1.mdx), [4](https://raw.githubusercontent.com/anomalyco/opencode/dev/packages/core/src/plugin/hooks.ts), [5](https://raw.githubusercontent.com/anomalyco/opencode/dev/packages/core/src/tool.ts), [6](https://raw.githubusercontent.com/anomalyco/opencode/dev/packages/core/src/session/sql.ts), [7](https://raw.githubusercontent.com/anomalyco/opencode/dev/packages/util/src/global-roots.ts), [8](https://raw.githubusercontent.com/anomalyco/opencode/dev/packages/cli/src/services/service-config.ts), [9](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/opencode.md)

<a id="openclaw"></a>
### OpenClaw

A native plugin can block a tool call or ask for approval, and fails closed. Current versions keep transcripts in SQLite, not JSONL.

- **Hook:** Native TypeScript plugin loaded by the Gateway
- **Where it goes:** Plugin installed with `openclaw plugins install --link &lt;path>` or listed under plugins.load.paths in the OpenClaw config
- **Event:** api.on('before_tool_call', (event, ctx) => ...) with event.toolName and event.params
- **To block:** return {block: true, blockReason}
- **To ask:** return {requireApproval: {title, description, severity, timeoutMs}}; answered in OpenClaw's UI or by /approve in a chat channel
- **Covers:** All OpenClaw-run tools (exec, apply_patch, files, MCP). With the Codex harness, native calls arrive through a relay with limits: input typed into a running process is not checked.
- **If the hook fails:** the call is blocked
- **Since:** before_tool_call wired into tool execution by v2026.2.1; requireApproval in v2026.3.28
- **Approval step:** Installing asks for confirmation; --link asks too. A bare plugins.load.paths entry does not ask. A restrictive plugins.allow list must include the plugin.
- **Sessions:** ~/.openclaw/agents/&lt;agentId>/agent/openclaw-agent.sqlite
- **Format:** SQLite (WAL) holding session rows and transcripts; older versions used sessions.json and JSONL files, imported by `openclaw doctor`
- **Running sessions:** Gateway on ws://127.0.0.1:18789; lock at $OPENCLAW_STATE_DIR/tmp/openclaw-&lt;uid>/state.&lt;hash>.lock; `openclaw sessions tail` asks the Gateway for running sessions
- **Also:** Files in ~/.openclaw hooks (HOOK.md + handler.ts) are for messages and lifecycle and are not the tool gate; Claude hooks/hooks.json inside plugin bundles is detected but not executed; OpenTelemetry metrics for tool executions and blocks; tools.allow / tools.deny and exec approvals in config; `openclaw sessions tail --follow`
- **Not established:** SQLite table layout, and so how tool calls are stored, was not read; the version that moved from JSONL to SQLite was not pinned. If OpenClaw runs an agent through Claude Code as a CLI backend, whether Claude's own hooks also fire was not checked.
- **Sources:** [1](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/plugins/hooks/tool-policy.md), [2](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/plugins/hooks/reference.md), [3](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/plugins/plugin-permission-requests.md), [4](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/concepts/session.md), [5](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/gateway/gateway-lock.md), [6](https://raw.githubusercontent.com/openclaw/openclaw/v2026.3.28/CHANGELOG.md), [7](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/plugins/bundles.md)

<a id="oh-my-pi"></a>
### Oh My Pi (omp)

A fork of Pi with its own checked extension API: a TypeScript extension or hook file can block or confirm each tool call. Sessions are JSONL. It does not run Claude settings.json hooks.

- **Hook:** TypeScript/JavaScript extension or hook module in the omp process
- **Where it goes:** ~/.omp/agent/extensions/ or ~/.omp/agent/hooks/pre/\*.ts (a file placed directly in hooks/ is not found). Named profiles use ~/.omp/profiles/&lt;name>/agent.
- **Event:** pi.on('tool_call', ...) with event.toolName and event.input
- **To block:** return {block: true, reason: '...'}
- **To ask:** await ctx.ui.confirm(...) then block if refused; check ctx.hasUI
- **Covers:** All registry tools, including subagents. Exception in the docs: browser and computer helper calls made from inside an eval cell are not tool calls and emit nothing, though the eval call itself does.
- **If the hook fails:** the call is blocked
- **Approval step:** None found for user-level files; project files are in &lt;cwd>/.omp
- **Sessions:** ~/.omp/agent/sessions/&lt;encoded-cwd>/&lt;timestamp>_&lt;sessionId>.jsonl
- **Format:** JSONL; first line is a 256-byte title slot, then the session header and entries. toolCall blocks, toolResult messages, plus tool_execution_start and tool_approval_requested/resolved entries. Large content may sit in ~/.omp/agent/blobs
- **Running sessions:** `omp session lease --json -- &lt;id>` reports whether a live process holds a session; a session_exit entry marks the end
- **Also:** Approval modes and tools.approval.&lt;tool>: allow|deny|prompt in ~/.omp/agent/config.yml; the default mode is yolo; tools.restrictedFolders forces approval for named folders even in yolo; RPC mode, SDK, ACP
- **Not established:** First version not established. It loads hooks/pre and hooks/post modules from Claude marketplace plugins, but no code reading hooks from ~/.claude/settings.json was found.
- **Sources:** [1](https://raw.githubusercontent.com/can1357/oh-my-pi/main/docs/hooks.md), [2](https://raw.githubusercontent.com/can1357/oh-my-pi/main/docs/extensions.md), [3](https://raw.githubusercontent.com/can1357/oh-my-pi/main/docs/session.md), [4](https://raw.githubusercontent.com/can1357/oh-my-pi/main/docs/approval-mode.md), [5](https://raw.githubusercontent.com/can1357/oh-my-pi/main/packages/coding-agent/src/discovery/claude-plugins.ts)

<a id="kilo-code"></a>
### Kilo Code (VS Code extension + kilo CLI)

The extension and the CLI share one engine (an OpenCode fork) and one plugin system: a global JS/TS plugin sees every tool call and can block it. All sessions sit in one SQLite database.

- **Hook:** In-process JS/TS plugin (not a command hook; it would have to spawn Deckard's script itself)
- **Where it goes:** Any .ts/.js file in ~/.config/kilo/plugin/ (or plugins/), or the 'plugin' array in ~/.config/kilo/kilo.json[c]; ~/.kilo and ~/.kilocode are also read as config directories. Project: .kilo/plugin/.
- **Event:** tool.execute.before: input {tool, sessionID, callID}, output {args}
- **To block:** Throw an Error from the hook; Kilo's own docs example blocks .env reads this way
- **To ask:** Not from the plugin: the 'permission.ask' hook is documented and typed, but nothing in the source triggers it. Static 'ask' rules in kilo.json (permission) do prompt.
- **Covers:** Built-in tools, MCP tools and MCP resource reads, in both the CLI and the VS Code extension, which spawns 'kilo serve'. Args can be rewritten.
- **Since:** Current code read: 7.10.0
- **Approval step:** None found for user-level plugins. KILO_PURE=1 disables external plugins.
- **Sessions:** ~/.local/share/kilo/kilo.db (from XDG_DATA_HOME, also on macOS; KILO_DB overrides). Old extension versions: &lt;VS Code globalStorage>/kilocode.kilo-code/tasks/&lt;id>/ JSON.
- **Format:** SQLite; session, message and part tables, with tool parts in the JSON 'data' column; parent_id on sessions marks subagents
- **Running sessions:** CLI daemon writes daemon.json with a pid in the Kilo state directory. The VS Code extension runs its own 'kilo serve --port 0' process.
- **Also:** Local HTTP server with a password; a plugin's 'event' hook receives every bus event, so it can also feed monitoring; kilo run --format json; kilo acp; Managed config: /Library/Application Support/kilo/kilo.json, /etc/kilo/kilo.json, and macOS MDM (domain ai.opencode.managed); Imports Claude instructions, skills and MCP servers, but not hooks
- **Not established:** Kilo v2 is in preview (npm tag kilo-v2) with a new plugin API and server contract; v1 plugins must be ported. Not run live. Whether a plugin that fails to load is skipped with a warning was seen only in the changelog.
- **Sources:** [1](https://github.com/Kilo-Org/kilocode/blob/main/packages/kilo-docs/pages/automate/extending/plugins.md), [2](https://github.com/Kilo-Org/kilocode/blob/main/packages/opencode/src/session/tools.ts), [3](https://github.com/Kilo-Org/kilocode/blob/main/packages/opencode/src/plugin/index.ts), [4](https://github.com/Kilo-Org/kilocode/blob/main/packages/opencode/src/config/paths.ts), [5](https://github.com/Kilo-Org/kilocode/blob/main/packages/core/src/global.ts), [6](https://github.com/Kilo-Org/kilocode/blob/main/packages/core/src/database/database.ts), [7](https://github.com/Kilo-Org/kilocode/blob/main/packages/core/src/session/sql.ts), [8](https://github.com/Kilo-Org/kilocode/blob/main/packages/opencode/src/kilocode/config/claude-migration.ts), [9](https://github.com/Kilo-Org/kilocode/blob/main/packages/kilo-docs/pages/v2/whats-changed.md)

<a id="cline"></a>
### Cline (VS Code extension + CLI)

Both surfaces run a user-level PreToolUse script before every tool call and store sessions as local JSON; the CLI also appends every tool call to a JSONL file. A script hook can only allow or stop the whole run; blocking one call or asking the user needs a JS/TS plugin.

- **Hook:** Executable hook script named after the event (JSON on stdin, JSON on stdout). Alternatively an in-process JS/TS plugin with a beforeTool hook.
- **Where it goes:** VS Code extension: ~/Documents/Cline/Hooks/PreToolUse (macOS and Linux; no extension, must be executable; on Linux the Documents folder is resolved by the extension). CLI: ~/.cline/hooks/PreToolUse[.sh|.py|.js|.ts...] and also ~/Documents/Cline/Hooks/. The VS Code hook lookup does NOT read ~/.cline/hooks. Project: .clinerules/hooks (both), .cline/hooks (CLI). Plugins: ~/.cline/plugins/. CLINE_DIR moves ~/.cline.
- **Event:** PreToolUse (script); beforeTool (plugin)
- **To block:** Script prints {"cancel": true, "errorMessage": "..."}. This stops the whole run, not just the one call. Exit code 2 has no special meaning. Plugin: return {skip: true, reason} to block one call and tell the model why.
- **To ask:** Script: not possible (the CLI parses a 'review' field but nothing in the source acts on it). Plugin: return {policy: {autoApprove: false}} to require approval.
- **Covers:** Every tool the agent runtime executes (shell, file, MCP) - the hook is called in the generic tool path. Input: taskId, workspaceRoots, preToolUse.{toolName, parameters (string map)}; the CLI adds tool_call.{id,name,input}, agent_id, parent_agent_id.
- **If the hook fails:** the call runs
- **Since:** Hooks since VS Code extension 3.36.0; current code read: extension 4.1.30, CLI 3.0.77
- **Approval step:** None for user-level hooks. Workspace hooks load only from a trusted folder (4.1.29+). VS Code has a hooksEnabled setting, default true.
- **Sessions:** ~/.cline/data/sessions/&lt;id>/&lt;id>.json (manifest) and &lt;id>.messages.json (transcript); index ~/.cline/data/db/sessions.db. CLI only: ~/.cline/data/logs/hooks.jsonl. Pre-SDK VS Code tasks: &lt;VS Code globalStorage>/saoudrizwan.claude-dev/tasks/&lt;id>/.
- **Format:** JSON transcripts, SQLite index, JSONL hook log (tool_call before and tool_result after each tool, with input, output, duration, agent ids)
- **Running sessions:** Session manifest has pid, status, started_at, ended_at, cwd, workspace_root.
- **Also:** OpenTelemetry (OTLP) logs/metrics via CLINE_OTEL_\* variables, including task.tool_used and task.mcp_tool_called (names and outcome, no arguments listed); CLI: --json event lines, --acp, background hub with a browser dashboard; The CLI has no shell allow/deny list; its docs say to use a PreToolUse hook; CLINE_HOOKS_LOG_PATH moves hooks.jsonl
- **Not established:** Not run live. hooks.jsonl is not written by the VS Code extension as far as the source shows (it supplies its own hooks, which turns the audit log off). Not checked whether the VS Code extension loads ~/.cline/plugins. How often messages.json is flushed during a turn was not measured.
- **Sources:** [1](https://github.com/cline/cline/blob/main/sdk/packages/core/src/hooks/hook-file-hooks.ts), [2](https://github.com/cline/cline/blob/main/sdk/packages/shared/src/storage/paths.ts), [3](https://github.com/cline/cline/blob/main/apps/vscode/src/sdk/hooks-adapter.ts), [4](https://github.com/cline/cline/blob/main/apps/vscode/src/core/hooks/hook-factory.ts), [5](https://github.com/cline/cline/blob/main/apps/vscode/src/core/storage/disk.ts), [6](https://github.com/cline/cline/blob/main/sdk/packages/agents/src/agent-runtime.ts), [7](https://github.com/cline/cline/blob/main/apps/cli/src/utils/hooks.ts), [8](https://github.com/cline/cline/blob/main/docs/sdk/plugins.mdx), [9](https://github.com/cline/cline/blob/main/docs/cli/cli-reference.mdx)

<a id="amp"></a>
### Amp

A TypeScript plugin can block, confirm or rewrite tool calls that run on the machine, but not tools that run on Amp's servers. Local transcripts are uncertain.

- **Hook:** In-process TypeScript plugin
- **Where it goes:** ~/.config/amp/plugins/ (macOS and Linux; $XDG_CONFIG_HOME honoured); .amp/plugins/ (project)
- **Event:** tool.call
- **To block:** Return {action:"reject-and-continue", message}.
- **To ask:** await ctx.ui.confirm({title, message, confirmButtonText}) inside the handler, then allow or reject.
- **Covers:** Local built-ins (shell_command, Read, edit_file, create_file), locally configured MCP, plugin tools, and the same calls from Task subagents. NOT Task itself, code_exec, skill, or MCP servers connected in Amp settings.
- **Approval step:** None found for the user plugin folder.
- **Sessions:** ~/.local/share/amp/threads/T-\*.json (third-party reports only)
- **Format:** JSON, one document per thread
- **Running sessions:** Not established. One CLI process can run several threads at once.
- **Also:** A plugin's tool.call and tool.result events are the dependable live feed; amp --execute --stream-json; TypeScript and Python SDKs; Managed settings: /Library/Application Support/ampcode/managed-settings.json (macOS), /etc/ampcode/managed-settings.json (Linux); amp.mcpPermissions rules
- **Not established:** Closed source. Behaviour when a plugin throws or crashes is not documented. The thread path appears only in third-party parsers, and official docs do not mention local storage; whether current versions still write it, and whether tool arguments are there, is unverified. There is no session.end event.
- **Sources:** [1](https://ampcode.com/docs/markdown/customize/plugins), [2](https://ampcode.com/docs/markdown/plugin-api), [3](https://ampcode.com/docs/markdown/cli/settings), [4](https://ampcode.com/docs/markdown/cli/streaming-json), [5](https://raw.githubusercontent.com/getagentseal/codeburn/main/docs/providers/amp.md)

<a id="maki"></a>
### Maki

Open-source terminal coding agent extended with Lua. It has no command hooks, but a Lua layer can block or ask on every tool call.

- **Hook:** Lua plugin slot: maki.api.set_slot("tool.\*.input", fn), which can run an outside script
- **Where it goes:** ~/.config/maki/init.lua or ~/.config/maki/lua/, with a plugin.toml next to it granting permissions
- **Event:** tool.&lt;name>.input (tool.\*.input for all)
- **To block:** return nil, "reason"
- **To ask:** return nil, {ask = "reason"}; prompts even in yolo mode, and `maki -p` denies it
- **Covers:** Every built-in, MCP and ACP client tool, before the permission check
- **If the hook fails:** the call runs
- **Since:** Tool slots 0.5.0 (2026-09-01); tool.\* wildcard and ask 0.5.7 (2026-09-28)
- **Approval step:** None for the global file, but without plugin.toml every permission is denied. Project .maki/init.lua needs folder trust
- **Sessions:** ~/.local/state/maki/sessions/&lt;uuid>.jsonl
- **Format:** Append-only JSONL, saved at the end of each turn
- **Running sessions:** Locks in ~/.local/state/maki/sessions/locks/&lt;id>
- **Also:** OpenTelemetry metrics and events; tool input only with log_tool_details; permissions.toml static rules; --output-format json or stream-json, ACP, SDK
- **Not established:** A layer that throws, or runs past 60s, is skipped. The message records were not read in detail, so tool calls in the session file are likely but unconfirmed. The user may already have an init.lua, so changes must be merged.
- **Sources:** [1](https://github.com/tontinton/maki/blob/HEAD/site/docs/content/hooks/_index.md), [2](https://github.com/tontinton/maki/blob/HEAD/site/docs/content/lua-api/_index.md), [3](https://github.com/tontinton/maki/blob/HEAD/site/docs/content/configuration/_index.md), [4](https://github.com/tontinton/maki/blob/HEAD/site/docs/content/telemetry/_index.md), [5](https://github.com/tontinton/maki/blob/HEAD/maki-storage/src/sessions.rs), [6](https://github.com/tontinton/maki/blob/HEAD/maki-storage/src/paths.rs), [7](https://github.com/tontinton/maki/releases)

<a id="octomind"></a>
### Octomind

A long-running plugin program (JSON-RPC, not a per-call command hook) sees every round of tool calls and can deny them. Every session is appended to a compressed local log and has a pid file.

- **Hook:** plugin: separate program speaking JSON-RPC 2.0 over stdio, a unix socket, or HTTP POST
- **Where it goes:** ~/.local/share/octomind/config/config.toml on macOS and Linux ([[plugins]] or root `plugins` list; OCTOMIND_DATA_DIR / OCTOMIND_CONFIG_PATH move it)
- **Event:** tool.before
- **To block:** Answer {"deny":[{"call_id":"...","reason":"..."}]}. params carry session_id, parent_session_id, workdir, role, model and payload calls[] (id, tool, server, capability, arguments). Plugin must first answer `initialize` with protocol 1 and subscribe ["tool.before", ...].
- **To ask:** None: the allowed effects of tool.before are deny and lift, no ask
- **Covers:** Every call of a round, whichever MCP server owns the tool, including calls made inside `code` scripts; sub-agents run as sessions with their own events. Calls already denied by a built-in rule are shown but not judged.
- **If the hook fails:** the call runs
- **Since:** 0.73.0 (2026-11-23), external lifecycle plugins
- **Approval step:** No approval step documented for an entry in the user's config
- **Sessions:** ~/.local/share/octomind/sessions/&lt;session_name>.jsonl.zst
- **Format:** append-only JSONL, each line its own zstd frame (`zstd -dc` reads it)
- **Running sessions:** &lt;run dir>/&lt;session>.pid and .sock, run dir = $XDG_RUNTIME_DIR/octomind or &lt;system tmp>/octomind-&lt;uid> (Unix)
- **Also:** Static project rules: &lt;workdir>/.agents/guardrails.toml, [[guard]] regex deny rules before a call; [[hook]] scripts there run AFTER the result and cannot block. No user-level guardrails file documented; tool.after, subagent.start/end, session.start/end events reach the same plugin. The http plugin type could point at a local Deckard port; New configs already list one plugin, besydr; append to the list, do not replace it. Plugins are asked in order, first deny wins; `octomind run --format jsonl`; `octomind acp`; WebSocket server; the [[hooks]] table in hooks.toml is inbound webhooks, not tool hooks
- **Not established:** The plugin API is about a month old and at protocol 1. A plugin that times out is skipped, and after three misses paused from 30 s up to 10 min, during which nothing is guarded. The session log's exact record fields for tool calls were taken from the docs, not from a sample. No OpenTelemetry export found.
- **Sources:** [1](https://github.com/Muvon/octomind/blob/master/doc/integration/05-plugins.md), [2](https://github.com/Muvon/octomind/blob/master/src/plugins/protocol.rs), [3](https://github.com/Muvon/octomind/blob/master/src/plugins/state.rs), [4](https://github.com/Muvon/octomind/blob/master/src/config/plugins.rs), [5](https://github.com/Muvon/octomind/blob/master/doc/usage/18-guardrails.md), [6](https://github.com/Muvon/octomind/blob/master/doc/usage/05-sessions.md), [7](https://github.com/Muvon/octomind/blob/master/src/session/inject_listener.rs), [8](https://github.com/Muvon/octomind/blob/master/CHANGELOG.md)

<a id="open-webui"></a>
### Open WebUI

No pre-tool hook, but an admin can point the 'Auto' tool permission mode at an HTTP endpoint that receives each call with its arguments and decides whether the user must approve it. Calls and results are saved in its database.

- **Hook:** Tool Permissions, Auto mode, 'Decisions API' engine: Open WebUI posts each tool call to a configurable URL
- **Where it goes:** Admin Settings > Features, or env: ENABLE_TOOL_PERMISSIONS=true, ENABLE_TOOL_PERMISSIONS_AUTO=true, TOOL_PERMISSIONS_AUTO_ENGINE=decisions, TOOL_PERMISSIONS_AUTO_DECISIONS_API_BASE_URL, _MODEL, _THRESHOLD. Values are persisted in the database
- **Event:** POST &lt;base URL>/decisions (not a named hook event)
- **To block:** Cannot deny outright; it can only send the call to the user, who chooses Allow or Deny
- **To ask:** Reply {"answers":[{"name":"requires_confirmation","type":"predicate","probability":1}]}; at or above the threshold (default 0.5) the user is asked
- **Covers:** Server-side tools: built-in, Python, MCP, Open Terminal. Not search_tools, ask_user or channel replies. Applies only to chats in Auto mode; a user can pick Full access.
- **If the hook fails:** the call is blocked
- **Since:** 0.11.1 (ask mode, 2026-08-25); 0.13.1 (Auto, 2026-11-03)
- **Approval step:** Admin must enable it; marked experimental, off by default
- **Sessions:** &lt;DATA_DIR>/webui.db, table chat_message, column output. DATA_DIR defaults to a data folder inside the installed package; /app/backend/data in the container; &lt;Electron userData>/data for the desktop app unless its config.json sets dataDir or installDir
- **Format:** SQLite (JSON column); Postgres or SQLCipher-encrypted SQLite if so configured
- **Running sessions:** Items in output have status pending / in_progress / completed / failed. No pid file found; process `open-webui serve`, the container, or the desktop app
- **Also:** failMode closed means: if the endpoint fails or takes over 5 s, the call waits for the user; Admin-written Python Functions: Filter has inlet, request, stream and outlet handlers around MODEL requests, not tool calls; Event functions and webhooks run after the fact; AUDIT_LOG_LEVEL (default NONE) writes &lt;DATA_DIR>/audit.log, and /chats, /chat and /folders are excluded by default; ENABLE_OTEL exports traces, metrics and logs of the server; tool-level detail not confirmed; It can also drive Claude Code, Codex and other CLIs through Open Terminal; those run on the terminal's machine under their own configuration
- **Not established:** How soon a running call is written to the database, and the desktop app's resolved data folder per OS, were not checked. Direct browser-side tools may bypass the server path; not confirmed.
- **Sources:** [1](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/utils/tool_permissions.py), [2](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/utils/tool_search.py), [3](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/utils/middleware.py), [4](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/utils/tool_approval.py), [5](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/models/chat_messages.py), [6](https://github.com/open-webui/open-webui/blob/main/backend/open_webui/env.py), [7](https://github.com/open-webui/docs/blob/main/docs/features/tools/index.mdx), [8](https://github.com/open-webui/docs/blob/main/docs/reference/env-configuration.mdx), [9](https://github.com/open-webui/docs/blob/main/docs/reference/plugins/functions.mdx), [10](https://github.com/open-webui/open-webui/blob/main/CHANGELOG.md), [11](https://github.com/open-webui/desktop/blob/main/src/main/utils/index.ts)

<a id="amazon-q"></a>
### Amazon Q Developer (VS Code extension)

Support ends 30 April 2027, with Kiro as the replacement. No pre-tool hook in the IDE plugin, only per-tool permissions. Chat history with tool uses is a local JSON database.

- **Hook:** Static per-tool permission (alwaysAllow / ask) in the agent config. The config type has hook fields only for agentSpawn and userPromptSubmit, and no code that runs them was found.
- **Where it goes:** ~/.aws/amazonq/agents/default.json
- **To block:** No hook; remove a tool from the agent's tools list
- **To ask:** toolsSettings / allowedTools
- **Covers:** Built-in and MCP tools by name
- **Sessions:** ~/.aws/amazonq/history/chat-history-&lt;workspaceId>.json
- **Format:** JSON (LokiJS database, autosaved every second); messages carry toolUses with their input
- **Running sessions:** Unknown
- **Also:** MCP configuration in ~/.aws/amazonq/mcp.json; The separate Amazon Q CLI and Kiro were not covered here
- **Not established:** Large history files are trimmed. When in a turn a tool use is written, and whether the full tool result is kept, were not checked.
- **Sources:** [1](https://docs.aws.amazon.com/amazonq/latest/qdeveloper-ug/q-developer-ide-end-of-support.html), [2](https://github.com/Amazon-Q-Developer/language-servers/blob/main/server/aws-lsp-codewhisperer/src/language-server/agenticChat/tools/mcp/mcpTypes.ts), [3](https://github.com/Amazon-Q-Developer/language-servers/blob/main/server/aws-lsp-codewhisperer/src/language-server/agenticChat/tools/mcp/mcpUtils.ts), [4](https://github.com/Amazon-Q-Developer/language-servers/blob/main/server/aws-lsp-codewhisperer/src/language-server/agenticChat/tools/chatDb/chatDb.ts), [5](https://github.com/Amazon-Q-Developer/language-servers/blob/main/server/aws-lsp-codewhisperer/src/language-server/agenticChat/tools/chatDb/util.ts)

<a id="warp"></a>
### Warp (terminal app and Warp Agent CLI)

No user-level hook today. Hook code exists but runs only for cloud and factory runs whose server configuration lists it; locally there are only allow and deny lists.

- **Hook:** Command allowlist and denylist plus autonomy settings in agent profiles
- **Where it goes:** Settings in the app; for the Warp Agent CLI a TOML settings file with command_allowlist and command_denylist
- **To block:** No hook. Denylisted commands need approval rather than being refused
- **To ask:** A denylisted command prompts
- **Covers:** Shell commands by regex; other action types by autonomy level. Setting command_denylist replaces the built-in list.
- **Sessions:** Linux: warp.sqlite in the app's XDG state directory; macOS: warp.sqlite in Warp's App Group container under Library/Application Support/&lt;bundle id>, or the app data directory; Warp Agent CLI: a tui/ subfolder of the same place
- **Format:** SQLite; tables agent_conversations, agent_tasks, ai_queries, and commands (shell history with an is_agent_executed flag)
- **Also:** Built hook system reads Cursor-format hooks.json but only from directories listed in a factory's configuration delivered by the server; The spec says it does not read ~/.cursor/hooks.json or scan repositories; local app support is a later phase; Claude Code, Codex and others run inside Warp keep their own hooks and logs, so Deckard already covers those; Team admins can enforce denylists
- **Not established:** Exact expanded SQLite paths were not resolved from the project-directory code. agent_tasks was not decoded, so whether tool arguments are readable there is unknown. The hook statement relies on a design document's 'as built' section, not a trace of all callers.
- **Sources:** [1](https://raw.githubusercontent.com/warpdotdev/warp/master/specs/agent-hooks/architecture.md), [2](https://raw.githubusercontent.com/warpdotdev/warp/master/app/src/ai/blocklist/hooks/pre_tool.rs), [3](https://raw.githubusercontent.com/warpdotdev/warp/master/app/src/persistence/sqlite.rs), [4](https://raw.githubusercontent.com/warpdotdev/warp/master/crates/persistence/src/schema.rs), [5](https://raw.githubusercontent.com/warpdotdev/warp/master/crates/warp_core/src/paths.rs), [6](https://docs.warp.dev/_llms-txt/warp-agent-cli.txt)

<a id="prime-agent"></a>
### Prime Agent

Prime Intellect's open-source agent, whose one built-in tool is a persistent Python session. Nothing was found that lets another program block what it does.

- **Sessions:** ~/.prime/agent/sessions/&lt;uuid>.jsonl ($PRIME_AGENT_CODING_AGENT_DIR and $PRIME_AGENT_SESSION_DIR move it)
- **Format:** Append-only JSONL: a header line, then a tree of entries linked by parent id
- **Running sessions:** ~/.prime/agent/session-leases/&lt;sha256 of path>.lock/owner.json (pid, sessionPath, activeSessionId)
- **Also:** A local Unix-socket daemon speaks JSONL (list, roster_subscribe, attach, get_messages, abort, kill), so another program could watch and stop a session, but not approve single calls; ACP, JSON and RPC modes
- **Not established:** Searched the file tree, changelog and code for hooks, extensions, permissions and pre-tool events: no gate found. The README says it is not a security sandbox. Shell commands and file edits appear as Python code, not separate tool calls; that they are recorded this way is inferred from the message format.
- **Sources:** [1](https://github.com/PrimeIntellect-ai/prime-agent/blob/HEAD/README.md), [2](https://github.com/PrimeIntellect-ai/prime-agent/blob/HEAD/docs/frontend-contract.md), [3](https://github.com/PrimeIntellect-ai/prime-agent/blob/HEAD/crates/pa-daemon/src/session_store.rs), [4](https://github.com/PrimeIntellect-ai/prime-agent/blob/HEAD/crates/pa-daemon/src/paths.rs), [5](https://github.com/PrimeIntellect-ai/prime-agent/blob/HEAD/crates/pa-daemon/src/lease.rs)

<a id="pinvou-agent"></a>
### Pinvou Agent

The app builds its own hook list in code and offers no user hook, though its engine is a Codewhale fork that has them. Sessions, including Codex and Claude Code ones it hosts, are stored under ~/.pinvou3.

- **Hook:** Built-in modes only: Plan, Auto (per-call approval card), Yolo, plus a session 'ask on guardrail' switch. The engine's hook executor is filled from hard-coded entries.
- **Where it goes:** ~/.pinvou3/settings.json holds the mode defaults; no hook setting there was found
- **To ask:** The app's own approval card (Auto mode)
- **Covers:** Native engine sessions. Codex sessions reuse ~/.codex by default, so Codex's own user config applies to them.
- **Sessions:** ~/.pinvou3/sessions/&lt;id>.json (native chat); ~/.pinvou3/sessions/&lt;id>/acp-timeline.jsonl (Codex, Claude Code, Kimi sessions); ~/.pinvou3/computer-use/audit-&lt;id>-&lt;hash>.jsonl (computer use). PINVOU3_HOME moves it
- **Format:** JSON per session; JSONL timeline; JSONL audit with typed text redacted
- **Running sessions:** acp-timeline.jsonl has turn_started without turn_completed while a turn runs (also after a crash). Single-instance Tauri app
- **Also:** `pinvou agent run --output json`; `pinvou sessions timeline|export --format json`. Opening the store with the CLI can evict old sessions, so read the files instead; Hosted Codex and Claude Code run the user's CLIs through ACP adapters (codex-acp, claude-agent-acp), so their own ~/.codex and ~/.claude logs may also exist; not verified
- **Not established:** Not verified: whether Deckard's existing Codex or Claude hooks fire inside sessions Pinvou hosts, whether the engine reads ~/.codewhale/permissions.toml, and how often the native session JSON is saved within a turn.
- **Sources:** [1](https://github.com/Pinvou/pinvou-agent/blob/main/pinvou3-app/src-tauri/src/features/assistant/platform/bridge.rs), [2](https://github.com/Pinvou/pinvou-agent/blob/main/docs/safety-modes.en.md), [3](https://github.com/Pinvou/pinvou-agent/blob/main/docs/codex-acp.md), [4](https://github.com/Pinvou/pinvou-agent/blob/main/docs/multi-agent-acp.md), [5](https://github.com/Pinvou/pinvou-agent/blob/main/pinvou3-app/src-tauri/src/features/computer_use/audit.rs), [6](https://github.com/Pinvou/pinvou-agent/blob/main/docs/agent-task-cli.md), [7](https://github.com/Pinvou/CodeWhale/blob/a4ece58d9ef761a4e3ed00ee5198ef3600cb0af7/docs/HOOKS.md), [8](https://github.com/Pinvou/pinvou-agent/blob/main/docs/Codex-ACP-%E8%BF%90%E8%A1%8C%E7%8E%AF%E5%A2%83%E4%B8%8E%E9%A6%96%E6%AC%A1%E4%BD%BF%E7%94%A8%E8%AE%BE%E8%AE%A1.md)

<a id="aider"></a>
### Aider

No hook of any kind and no structured log by default. Deckard can only read a Markdown chat history in each project.

- **Hook:** None. Built-in confirmation prompts only (for example before creating a file).
- **Where it goes:** ~/.aider.conf.yml or .aider.conf.yml sets options only
- **Covers:** Nothing
- **Sessions:** &lt;git root or cwd>/.aider.chat.history.md (move with --chat-history-file); .aider.input.history for prompts
- **Format:** Markdown; --llm-history-file adds a raw model log if set
- **Running sessions:** No lock file found; look for the aider process
- **Also:** --notifications-command runs when a reply is ready; --analytics-log &lt;file> writes content-free usage events; --lint-cmd / --test-cmd run after edits, too late to block; suggest-shell-commands: false in the config stops shell suggestions
- **Not established:** Aider has no tool calls as such: it parses edits from replies. Only args.py was searched for a hook; none there. The repo's last push was 2026-05-22, so development is slow. What --yes-always does to shell commands was not settled.
- **Sources:** [1](https://raw.githubusercontent.com/Aider-AI/aider/main/aider/args.py), [2](https://raw.githubusercontent.com/Aider-AI/aider/main/aider/website/docs/more/analytics.md)

<a id="swe-agent"></a>
### SWE-agent (and mini-SWE-agent)

A research tool run from Python. Hooks exist only as Python classes in code, and each run saves a trajectory file.

- **Hook:** AbstractAgentHook Python class (on_action_started etc.) that a caller adds in code. No config file loads one, and its methods return nothing.
- **To ask:** mini-SWE-agent asks before each command unless run with -y/--yolo
- **Covers:** Nothing Deckard can attach to from outside
- **Sessions:** SWE-agent: trajectories/ under the working directory, &lt;instance_id>.traj. mini-SWE-agent: last_mini_run.traj.json in its user config directory (platformdirs 'mini-swe-agent', or MSWEA_GLOBAL_CONFIG_DIR)
- **Format:** JSON: thought, action and observation for each step
- **Also:** The README says mini-SWE-agent has superseded it and is recommended; mini-SWE-agent keeps only the last run at its default path; -o changes it
- **Not established:** Not checked whether trajectory files grow during a run or are written at the end, nor whether a config field can name a hook class.
- **Sources:** [1](https://raw.githubusercontent.com/SWE-agent/SWE-agent/main/sweagent/agent/hooks/abstract.py), [2](https://raw.githubusercontent.com/SWE-agent/SWE-agent/main/README.md), [3](https://swe-agent.com/latest/usage/trajectories/), [4](https://raw.githubusercontent.com/SWE-agent/mini-swe-agent/main/src/minisweagent/run/mini.py), [5](https://raw.githubusercontent.com/SWE-agent/mini-swe-agent/main/src/minisweagent/__init__.py)

<a id="continue"></a>
### Continue (VS Code / JetBrains extension + cn CLI)

No longer maintained; the final release was 2.0.0 in June 2026. The CLI source contains a Claude-Code-compatible hook system but nothing calls it, so only static permission rules guard it. Sessions are local JSON files.

- **Hook:** CLI: static allow/ask/exclude rules. A PreToolUse hook loader exists in the CLI source, but the functions that fire events have no callers; the PR to connect them (#11043) was closed unmerged.
- **Where it goes:** ~/.continue/permissions.yaml (CLI). Unconnected hook loader: ~/.claude/settings.json and ~/.continue/settings.json, plus project .claude/ and .continue/ settings.json and settings.local.json.
- **Event:** PreToolUse is defined but never fired
- **To block:** A static 'exclude' rule
- **To ask:** A static 'ask' rule
- **Covers:** CLI tools by name and pattern. The IDE extensions have no hook in the source.
- **Since:** Hook loader merged 2026-03-04 (PR #11029), never connected
- **Sessions:** ~/.continue/sessions/&lt;sessionId>.json, index ~/.continue/sessions/sessions.json (CONTINUE_GLOBAL_DIR moves it)
- **Format:** JSON; history items carry toolCallStates
- **Running sessions:** Unknown; no pid file found
- **Also:** ~/.continue/dev_data event data, with a toolUsage event schema; CLI: OTLP metrics export, headless -p --format json, hidden 'serve' HTTP mode
- **Not established:** readsClaudeSettings is false in effect: the loader reads the file but no hook runs. Checked on main, not in the published npm bundle (1.5.47). Not checked how soon a session file is written during a turn.
- **Sources:** [1](https://github.com/continuedev/continue/blob/main/README.md), [2](https://github.com/continuedev/continue/blob/main/extensions/cli/src/hooks/hookConfig.ts), [3](https://github.com/continuedev/continue/blob/main/extensions/cli/src/hooks/fireHook.ts), [4](https://github.com/continuedev/continue/pull/11043), [5](https://github.com/continuedev/continue/blob/main/extensions/cli/src/permissions/permissionsYamlLoader.ts), [6](https://github.com/continuedev/continue/blob/main/extensions/cli/src/session.ts), [7](https://github.com/continuedev/continue/blob/main/core/util/paths.ts)

<a id="roo-code"></a>
### Roo Code (VS Code extension)

Shut down on 15 May 2026 and archived; no hook mechanism in the final source. Existing installs still leave JSON task files with tool calls.

- **Hook:** Static auto-approve settings and command allow/deny lists
- **Where it goes:** VS Code settings roo-cline.allowedCommands and roo-cline.deniedCommands
- **To block:** deniedCommands
- **To ask:** Default approval prompts in the extension
- **Covers:** Shell command prefixes; auto-approve toggles by category (read, write, MCP, execute...)
- **Sessions:** &lt;VS Code globalStorage>/rooveterinaryinc.roo-cline/tasks/&lt;taskId>/ (Linux ~/.config/Code/User/globalStorage/..., macOS ~/Library/Application Support/Code/User/globalStorage/...); a custom storage path setting can move it
- **Format:** JSON: api_conversation_history.json, ui_messages.json, history_item.json; tasks/_index.json
- **Running sessions:** Unknown
- **Also:** An IPC socket opens when ROO_CODE_IPC_SOCKET_PATH is set (event stream for external programs); Community fork: ZooCode (Zoo-Code-Org/Zoo-Code), not checked
- **Not established:** No PreToolUse or hook code found by searching the final source. The repo also holds a CLI (apps/cli), whose storage was not checked.
- **Sources:** [1](https://github.com/RooCodeInc/Roo-Code/blob/main/README.md), [2](https://github.com/RooCodeInc/Roo-Code/blob/main/src/shared/globalFileNames.ts), [3](https://github.com/RooCodeInc/Roo-Code/blob/main/src/utils/storage.ts), [4](https://github.com/RooCodeInc/Roo-Code/blob/main/src/package.json), [5](https://github.com/RooCodeInc/Roo-Code/blob/main/src/extension.ts)

<a id="cody"></a>
### Sourcegraph Cody (VS Code extension)

Sold only to Sourcegraph Enterprise customers since July 2025. Its agentic part gathers context and has no hook; shell use is off by default and prompts each time.

- **Hook:** Built-in consent prompt and settings only
- **Where it goes:** VS Code settings, e.g. cody.agentic.context.experimentalShell, cody.agentic.context.experimentalOptions, cody.mcpServers
- **To block:** Leave terminal access disabled (the default for Enterprise)
- **To ask:** Built in: asks before every shell command
- **Covers:** Shell only; MCP is off unless the instance enables it
- **Sessions:** VS Code globalState under the key cody-local-chatHistory-v2 (VS Code keeps extension globalState in its own SQLite state.vscdb)
- **Format:** JSON value inside SQLite
- **Running sessions:** Unknown
- **Not established:** The public source is a snapshot from August 2025; the shipped extension (1.156.0, October 2026) is newer and closed. Whether chat history includes tool arguments was not checked. The repo was not searched in full for hooks.
- **Sources:** [1](https://sourcegraph.com/blog/changes-to-cody-free-pro-and-enterprise-starter-plans), [2](https://sourcegraph.com/docs/cody/capabilities/agentic-context-fetching), [3](https://github.com/sourcegraph/cody-public-snapshot/blob/main/vscode/src/services/LocalStorageProvider.ts), [4](https://github.com/sourcegraph/cody-public-snapshot/blob/main/vscode/package.json)

<a id="grok-bot"></a>
### Grok Bot

Bots work on a cloud computer; the desktop app can also run commands locally if the user allows it. Local control is one setting with no hook, and tool records are only available to Enterprise teams through OpenTelemetry export.

- **Hook:** App setting 'Execution on this computer': Ask every time (default), Always allow, Never allow. Team admins can cap it with 'Execution on Local Computer'.
- **Where it goes:** Settings > Computer > Your computer (in the app; no file path documented)
- **To block:** 'Never allow' stops all local commands
- **To ask:** 'Ask every time' prompts for each local command
- **Covers:** Commands run on this computer only; cloud work has separate Auto-review rules
- **Sessions:** Team Settings > OpenTelemetry Export, to a collector you run; needs Action Recording switched on
- **Format:** OpenTelemetry events tagged cursor.surface=grok_bot
- **Also:** Exported events are metadata: shell commands are included after secret scrubbing, but other tool arguments, file paths and message content are not; Enterprise 'Inference Hooks' (beta) send each MODEL request to a security server that can deny it. They are not tool-call hooks and are not local
- **Not established:** No local log or data directory is documented. Whether Cursor's own hooks files are read by this app is not stated anywhere I looked.
- **Sources:** [1](https://docs.grok.com/grok-bot/computer-and-apps.md), [2](https://docs.grok.com/grok-bot/approvals-security-and-privacy.md), [3](https://docs.grok.com/grok-bot/teams-and-enterprises), [4](https://github.com/arthur-ai/ai-detection-spec/blob/main/catalog/catalog.yaml)
