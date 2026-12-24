#!/usr/bin/env python3
"""Count tool calls made by local coding agents in the last N hours.

Reads only local session logs, never the network:
  Claude Code  ~/.claude/projects/**/*.jsonl          (assistant tool_use blocks)
  Codex        ~/.codex/{sessions,archived_sessions}/**/*.jsonl
                                                     (response_item *_call items)

Extra Claude/Codex homes come from CLAUDE_CONFIG_DIR / CODEX_HOME and from the
Omarchy agent-account registry, when present. Only files modified inside the
window are opened. Each call is counted once by its id, so a session that was
resumed or forked into a second file is not double counted.

Runs on Linux and macOS, with Python 3.9 or newer (the python3 macOS ships).

Prints one JSON object on stdout.

  collect.py                 counts for the last 24 hours
  collect.py --hours 168     counts for the last 7 days
  collect.py --event ID      one guarded action and the session around it
  collect.py --live          the newest tool calls, one by one, for the live table
  collect.py --live --agent ID
                             the newest tool calls of one agent (an id from --agents),
                             or of a harness (claude or codex)
  collect.py --agents [--hours 24]
                             every agent seen: sessions, subagents and runs, and
                             which of them are running now
  collect.py --swarm [--minutes 60]
                             the agents active lately and the messages between them

--agents and --live also list the other agents the guard is in, from the calls
its hook keeps in ~/.local/state/agent-guard/calls.jsonl.
"""

import json
import os
import re
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

HOURS = 24
MAX_TOOLS = 40          # tool rows kept per agent
MAX_NAME = 80           # characters kept of a tool name
MAX_LINE = 4 * 1024 * 1024  # skip absurd lines rather than parse them

CODEX_CALL_TYPES = {
    "function_call": None,
    "custom_tool_call": None,
    "local_shell_call": "shell",
    "web_search_call": "web_search",
    "tool_search_call": "tool_search",
    "image_generation_call": "image_generation",
    "mcp_tool_call": None,
}


FRACTION = re.compile(r"\.(\d+)")


def parse_time(value):
    if not isinstance(value, str) or not value:
        return None
    # Python before 3.11 only reads 3 or 6 fractional digits.
    value = FRACTION.sub(lambda m: "." + (m.group(1) + "000000")[:6], value.replace("Z", "+00:00"), count=1)
    try:
        return datetime.fromisoformat(value).timestamp()
    except ValueError:
        return None


def clean_name(value, fallback="unknown"):
    name = value if isinstance(value, str) and value else fallback
    name = "".join(ch for ch in name if ch.isprintable())
    return name[:MAX_NAME] or fallback


def recent_jsonl(roots, since):
    seen = set()
    for root in roots:
        if not root.is_dir():
            continue
        for path in root.rglob("*.jsonl"):
            try:
                real = path.resolve()
                if real in seen or path.stat().st_mtime < since:
                    continue
            except OSError:
                continue
            seen.add(real)
            yield path


def lines(path, needle):
    try:
        with open(path, "rb") as handle:
            for raw in handle:
                if needle not in raw or len(raw) > MAX_LINE:
                    continue
                try:
                    yield json.loads(raw)
                except (ValueError, UnicodeDecodeError):
                    continue
    except OSError:
        return


READ_TOOLS = {"Read", "Grep", "Glob", "LS", "NotebookRead", "read", "read_file", "view_image", "list_dir",
              "grep", "glob", "find", "search", "list_files"}
RUN_TOOLS = {"Bash", "BashOutput", "KillShell", "shell", "local_shell", "exec_command", "exec", "write_stdin",
             "unified_exec", "shell_command"}
EDIT_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit", "apply_patch", "write_file", "edit_file"}
CATEGORIES = ("read", "run", "edit", "other")


def category(tool):
    """read | run | edit | other: what kind of action a tool call is."""
    if tool in EDIT_TOOLS:
        return "edit"
    if tool in READ_TOOLS:
        return "read"
    if tool in RUN_TOOLS:
        return "run"
    return "other"


class Window:
    """The time span shown: the last 24 hours in hourly buckets, or the last
    7 days in 6-hour buckets."""
    def __init__(self, now, hours):
        self.now = now
        self.hours = hours
        self.bucket_hours = 1 if hours <= 24 else 6
        self.buckets = hours // self.bucket_hours
        self.since = now - hours * 3600

    def bucket(self, stamp):
        index = self.buckets - 1 - int((self.now - stamp) // (3600 * self.bucket_hours))
        return max(0, min(self.buckets - 1, index))


class Tally:
    def __init__(self, agent_id, name, window):
        self.id = agent_id
        self.name = name
        self.window = window
        self.now = window.now
        self.since = window.since
        self.ids = set()
        self.tools = {}
        self.hourly = [0] * window.buckets
        self.by_hour = [0] * 24          # calls per hour of the day, local time
        self.categories = dict.fromkeys(CATEGORIES, 0)
        self.sessions = set()
        self.total = 0

    def add(self, call_id, tool, stamp, session):
        if stamp is None or stamp < self.since or stamp > self.now + 300:
            return
        if call_id:
            if call_id in self.ids:
                return
            self.ids.add(call_id)
        self.total += 1
        self.tools[tool] = self.tools.get(tool, 0) + 1
        self.hourly[self.window.bucket(stamp)] += 1
        self.by_hour[time.localtime(stamp).tm_hour] += 1
        self.categories[category(tool)] += 1
        self.sessions.add(session)

    def record(self):
        tools = sorted(self.tools.items(), key=lambda kv: (-kv[1], kv[0]))
        return {
            "id": self.id,
            "name": self.name,
            "total": self.total,
            "sessions": len(self.sessions),
            "busiestHour": self.by_hour.index(max(self.by_hour)) if self.total else None,
            "categories": self.categories,
            "tools": [{"name": n, "count": c} for n, c in tools[:MAX_TOOLS]],
            "otherTools": sum(c for _, c in tools[MAX_TOOLS:]),
            "hourly": self.hourly,
        }


def registry_homes(provider):
    state = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
    path = state / "omarchy/agents/accounts" / f"{provider}.json"
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError):
        return []
    homes = []
    for account in data.get("accounts", []) if isinstance(data, dict) else []:
        home = account.get("home") if isinstance(account, dict) else None
        if isinstance(home, str) and home:
            homes.append(Path(home))
    return homes


def homes(provider, env, default):
    found = [default]
    if os.environ.get(env):
        found.append(Path(os.environ[env]))
    found += registry_homes(provider)
    if provider == "claude":
        state = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state")
        found.append(state / "omarchy/agents/accounts/claude/.primary")
    unique = []
    for home in found:
        if home not in unique:
            unique.append(home)
    return unique


def scan_claude(tally):
    roots = [home / "projects" for home in homes("claude", "CLAUDE_CONFIG_DIR", Path.home() / ".claude")]
    for path in recent_jsonl(roots, tally.since):
        for entry in lines(path, b'"tool_use"'):
            if not isinstance(entry, dict) or entry.get("type") != "assistant":
                continue
            message = entry.get("message")
            content = message.get("content") if isinstance(message, dict) else None
            if not isinstance(content, list):
                continue
            stamp = parse_time(entry.get("timestamp"))
            session = entry.get("sessionId") or str(path)
            for block in content:
                if isinstance(block, dict) and block.get("type") == "tool_use":
                    tally.add(block.get("id"), clean_name(block.get("name")), stamp, session)


def scan_codex(tally):
    roots = []
    for home in homes("codex", "CODEX_HOME", Path.home() / ".codex"):
        roots += [home / "sessions", home / "archived_sessions"]
    for path in recent_jsonl(roots, tally.since):
        for entry in lines(path, b'_call"'):
            if not isinstance(entry, dict) or entry.get("type") != "response_item":
                continue
            payload = entry.get("payload")
            if not isinstance(payload, dict):
                continue
            kind = payload.get("type")
            if kind not in CODEX_CALL_TYPES:
                continue
            name = CODEX_CALL_TYPES[kind] or clean_name(payload.get("name"), kind)
            call_id = payload.get("call_id") or payload.get("id")
            tally.add(call_id, name, parse_time(entry.get("timestamp")), str(path))


# ------------------------------------------------------------------ permissions
#
# Each agent's record gets a "permissions" object:
#   settings: [{key, value}]        value None = not set, the agent's default applies
#   rules:    [{decision, rule, scope}]  decision allow|ask|deny; scope "managed",
#                                   "user", or a project path
#   projects: [{path, value}]       Codex: trust level; Claude: a project's own mode
#   projectKey: "trust" | "mode"
#   hooks:    number of hooks that run before a tool call or on a permission request
#
# Project settings files are written by whoever wrote the repo: everything is
# read as data, bounded, and never executed.

MAX_RULES = 300
MANAGED_SETTINGS = Path("/Library/Application Support/ClaudeCode/managed-settings.json") if sys.platform == "darwin" \
    else Path("/etc/claude-code/managed-settings.json")
MAX_PROJECTS = 100
MAX_TEXT = 200
MAX_CONFIG = 8 * 1024 * 1024


def printable(value, limit):
    return "".join(ch for ch in str(value) if ch.isprintable())[:limit]


def short(value, limit=MAX_TEXT):
    return printable(value, limit) if value is not None else None


def tidy_path(path):
    home = str(Path.home())
    path = str(path)
    return short("~" + path[len(home):] if path == home or path.startswith(home + "/") else path, 500)


def read_json(path):
    try:
        if path.stat().st_size > MAX_CONFIG:
            return {}
        data = json.loads(path.read_text())
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def claude_permissions():
    perms = {"settings": [], "rules": [], "projects": [], "projectKey": "mode", "hooks": 0}
    managed = read_json(MANAGED_SETTINGS)
    user_home = Path(os.environ.get("CLAUDE_CONFIG_DIR") or Path.home() / ".claude")
    user = read_json(user_home / "settings.json")
    perms["file"] = tidy_path(user_home / "settings.json")

    def take_rules(settings, scope):
        block = settings.get("permissions")
        if not isinstance(block, dict):
            return
        for decision in ("deny", "ask", "allow"):
            rules = block.get(decision)
            for rule in rules if isinstance(rules, list) else []:
                if isinstance(rule, str) and len(perms["rules"]) < MAX_RULES:
                    perms["rules"].append({"decision": decision, "rule": short(rule), "scope": scope})

    def take_hooks(settings):
        hooks = settings.get("hooks")
        if not isinstance(hooks, dict):
            return
        for event in ("PreToolUse", "PermissionRequest"):
            groups = hooks.get(event)
            for group in groups if isinstance(groups, list) else []:
                inner = group.get("hooks") if isinstance(group, dict) else None
                perms["hooks"] += len(inner) if isinstance(inner, list) else 1

    def mode_of(settings):
        block = settings.get("permissions")
        return block.get("defaultMode") if isinstance(block, dict) else None

    take_rules(managed, "managed")
    take_rules(user, "user")
    take_hooks(managed)
    take_hooks(user)

    sandbox = user.get("sandbox") if isinstance(user.get("sandbox"), dict) else {}
    managed_sandbox = managed.get("sandbox") if isinstance(managed.get("sandbox"), dict) else {}
    enabled = managed_sandbox.get("enabled", sandbox.get("enabled"))
    perms["settings"] = [
        {"key": "mode", "value": short(mode_of(managed) or mode_of(user))},
        {"key": "sandbox", "value": None if enabled is None else ("on" if enabled else "off")},
    ]
    if managed.get("disableBypassPermissionsMode") or (managed.get("permissions") or {}).get("disableBypassPermissionsMode"):
        perms["settings"].append({"key": "bypassDisabled", "value": "yes"})

    # Projects Claude Code has opened, from ~/.claude.json (only its project keys
    # are used; the file also holds account data, which is never copied out).
    state = read_json(Path.home() / ".claude.json")
    projects = state.get("projects") if isinstance(state.get("projects"), dict) else {}
    for path, entry in list(projects.items())[:MAX_PROJECTS]:
        root = Path(path)
        scope = tidy_path(root)
        if isinstance(entry, dict) and isinstance(entry.get("allowedTools"), list):
            for tool in entry["allowedTools"]:
                if isinstance(tool, str) and len(perms["rules"]) < MAX_RULES:
                    perms["rules"].append({"decision": "allow", "rule": short(tool), "scope": scope})
        mode = None
        for name in ("settings.json", "settings.local.json"):
            settings = read_json(root / ".claude" / name)
            take_rules(settings, scope)
            take_hooks(settings)
            mode = mode_of(settings) or mode
        if mode:
            perms["projects"].append({"path": scope, "value": short(mode)})
    return perms


def parse_codex_rules(path, scope, perms):
    """prefix_rule(pattern=[...], decision="...") lines of an execpolicy file.
    Parsed with ast as literal data only, never evaluated."""
    import ast

    decisions = {"allow": "allow", "prompt": "ask", "forbidden": "deny"}

    def token(value):
        if isinstance(value, list):
            return "{" + "|".join(str(v) for v in value) + "}"
        return str(value)

    try:
        if path.stat().st_size > MAX_CONFIG:
            return
        text = path.read_text()
    except OSError:
        return
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("prefix_rule(") or len(perms["rules"]) >= MAX_RULES:
            continue
        try:
            call = ast.parse(line, mode="eval").body
            args = {kw.arg: ast.literal_eval(kw.value) for kw in call.keywords}
        except (SyntaxError, ValueError, AttributeError, TypeError):
            continue
        pattern = args.get("pattern")
        if not isinstance(pattern, list):
            continue
        decision = decisions.get(args.get("decision", "allow"), "ask")
        perms["rules"].append({"decision": decision, "rule": short(" ".join(token(p) for p in pattern)), "scope": scope})


# ------------------------------------------------------------------ toml
#
# tomllib arrived in Python 3.11; macOS's python3 is 3.9. Codex's config.toml
# only needs plain tables and key = value lines here, so this reads that much
# of TOML and skips what it doesn't understand (multi-line arrays and strings,
# inline tables), rather than adding a dependency.

TOML_KEY = re.compile(r'\s*(?:"((?:[^"\\]|\\.)*)"|\'([^\']*)\'|([A-Za-z0-9_-]+))\s*')


def toml_keys(text):
    """Parse a dotted key like a."b c".d; return (parts, rest) or (None, text)."""
    parts, pos = [], 0
    while True:
        m = TOML_KEY.match(text, pos)
        if not m:
            return None, text
        basic, literal, bare = m.groups()
        parts.append(json.loads('"' + basic + '"') if basic is not None else literal if literal is not None else bare)
        pos = m.end()
        if pos < len(text) and text[pos] == ".":
            pos += 1
            continue
        return parts, text[pos:]


def toml_value(text):
    text = text.strip()
    if text.startswith('"') and not text.startswith('"""'):
        m = re.match(r'"((?:[^"\\]|\\.)*)"\s*(#.*)?$', text)
        return json.loads('"' + m.group(1) + '"') if m else None
    if text.startswith("'") and not text.startswith("'''"):
        m = re.match(r"'([^']*)'\s*(#.*)?$", text)
        return m.group(1) if m else None
    text = text.split("#", 1)[0].strip()
    if text in ("true", "false"):
        return text == "true"
    if re.fullmatch(r"[+-]?\d[\d_]*", text):
        return int(text.replace("_", ""))
    if text.startswith("[") and text.endswith("]"):
        items = [toml_value(item) for item in re.findall(r'"(?:[^"\\]|\\.)*"|\'[^\']*\'|[^,\s\[\]]+', text[1:-1])]
        return [item for item in items if item is not None]
    return None


def toml_loads(text):
    try:
        import tomllib
        return tomllib.loads(text)
    except ImportError:
        pass
    root, table, fence = {}, None, None
    table = root
    for line in text.splitlines():
        if fence:                                   # inside a multi-line string
            if fence in line:
                fence = None
            continue
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if stripped.startswith("["):
            array = stripped.startswith("[[")
            parts, rest = toml_keys(stripped[2 if array else 1:])
            if parts is None or not rest.strip().startswith("]]" if array else "]"):
                table = {}                           # unreadable header: drop its keys
                continue
            if array:
                table = {}                           # arrays of tables aren't needed here
                continue
            table = root
            for part in parts:
                nxt = table.get(part)
                if not isinstance(nxt, dict):
                    nxt = table[part] = {}
                table = nxt
            continue
        parts, rest = toml_keys(stripped)
        if parts is None or not rest.startswith("="):
            continue
        raw = rest[1:].strip()
        for quote in ('"""', "'''"):
            if raw.startswith(quote) and raw.count(quote) == 1:
                fence = quote
        target = table
        for part in parts[:-1]:
            nxt = target.get(part)
            if not isinstance(nxt, dict):
                nxt = target[part] = {}
            target = nxt
        value = toml_value(raw)
        if value is not None:
            target[parts[-1]] = value
    return root


def codex_permissions():
    perms = {"settings": [], "rules": [], "projects": [], "projectKey": "trust", "hooks": 0}
    home = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
    perms["file"] = tidy_path(home / "config.toml")
    try:
        config = toml_loads((home / "config.toml").read_text()) if (home / "config.toml").stat().st_size < MAX_CONFIG else {}
    except (OSError, ValueError):
        config = {}

    profile_name = config.get("profile")
    profiles = config.get("profiles") if isinstance(config.get("profiles"), dict) else {}
    profile = profiles.get(profile_name) if isinstance(profiles.get(profile_name), dict) else {}

    def setting(key):
        return profile.get(key, config.get(key))

    workspace = setting("sandbox_workspace_write")
    network = workspace.get("network_access") if isinstance(workspace, dict) else None
    perms["settings"] = [
        {"key": "approval", "value": short(setting("approval_policy"))},
        {"key": "sandbox", "value": short(setting("sandbox_mode"))},
        {"key": "network", "value": None if network is None else ("on" if network else "off")},
    ]
    if profile_name:
        perms["settings"].insert(0, {"key": "profile", "value": short(profile_name)})

    projects = config.get("projects") if isinstance(config.get("projects"), dict) else {}
    for path, entry in list(projects.items())[:MAX_PROJECTS]:
        trust = entry.get("trust_level") if isinstance(entry, dict) else None
        if trust:
            perms["projects"].append({"path": tidy_path(path), "value": short(trust)})

    rules_dir = home / "rules"
    if rules_dir.is_dir():
        for path in sorted(rules_dir.glob("*.rules")):
            parse_codex_rules(path, "user", perms)

    hooks = read_json(home / "hooks.json").get("hooks")
    if isinstance(hooks, dict):
        for event in ("PreToolUse", "PermissionRequest"):
            groups = hooks.get(event)
            for group in groups if isinstance(groups, list) else []:
                inner = group.get("hooks") if isinstance(group, dict) else None
                perms["hooks"] += len(inner) if isinstance(inner, list) else 1
    return perms


# ------------------------------------------------------------------ guarded actions
#
# agent-guard logs each call it blocked, asked about or flagged. These are read
# as data the agents influenced: paths and inputs are bounded and shown as text.

GUARD_STATE = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "agent-guard"
OUTCOMES = ("block", "ask", "flag")
MAX_GUARDED = 200
EVENT_ID = re.compile(r"^[0-9]{10,16}-[0-9a-z]{1,12}$")
DENIED = re.compile(r"reject|denied|declin|doesn't want|did not allow|not allowed|permission to use", re.I)
SUMMARY_KEYS = ("file_path", "notebook_path", "path", "command", "cmd", "pattern", "url", "query")


def read_events(since):
    """Every guard event after `since`, oldest first, each with an id."""
    out = []
    for path in (GUARD_STATE / "events.jsonl.1", GUARD_STATE / "events.jsonl"):
        for i, event in enumerate(lines(path, b'"outcome"') if path.exists() else []):
            if not isinstance(event, dict) or event.get("outcome") not in OUTCOMES:
                continue
            ts = event.get("ts")
            if not isinstance(ts, (int, float)) or ts / 1000 < since:
                continue
            ident = event.get("id")
            if not (isinstance(ident, str) and EVENT_ID.match(ident)):
                ident = f"{int(ts)}-o{i}"        # logged before events had ids
            event["id"] = ident
            out.append(event)
    return out


def builtin_patterns():
    """The patterns of the guard's own always-on rules (as hook.py writes
    them), for events logged before events named their rules' ids."""
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "agent-guard"
    share = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "agent-guard"
    found = {str(config / "api-key"), str(config) + "/**", str(share) + "/**", str(GUARD_STATE) + "/**",
             "~/.claude/settings.json", "~/.codex/hooks.json", "~/.codex/config.toml"}
    try:
        source = (share / "source").read_text().strip()
        if source.startswith("/"):
            found.add(source + "/**")
    except OSError:
        pass
    found.add(str(Path.home() / ".config/omarchy/plugins/thomas.tool-calls/guard") + "/**")
    return found


BUILTIN_PATTERNS = builtin_patterns()


def policy_names():
    """Pattern -> name from the live policy, for events logged without one."""
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "agent-guard"
    rules = read_json(config / "policy.json").get("rules")
    return {r["pattern"]: str(r.get("name") or r.get("reason") or "") for r in rules if isinstance(r, dict)
            and isinstance(r.get("pattern"), str)} if isinstance(rules, list) else {}


POLICY_NAMES = policy_names()


def rule_of(event):
    rule = event.get("rule") if isinstance(event.get("rule"), dict) else {}
    patterns = event.get("rules") if isinstance(event.get("rules"), list) else []
    pattern = rule.get("pattern") or (patterns[0] if patterns else "")
    ids = event.get("ruleIds") if isinstance(event.get("ruleIds"), list) else []
    builtin = (str(rule.get("id") or "").startswith("builtin-") or any(str(i).startswith("builtin-") for i in ids)
               or (not rule and pattern in BUILTIN_PATTERNS))
    return {
        "name": short(rule.get("name") or ("Deckard itself" if builtin else POLICY_NAMES.get(pattern, ""))) or "",
        "pattern": short(pattern) or "",
        "action": rule.get("action") if rule.get("action") in OUTCOMES else event["outcome"],
        "builtin": builtin,
    }


def target_of(event):
    target = event.get("target")
    if not isinstance(target, str) or not target:
        targets = event.get("targets") if isinstance(event.get("targets"), list) else []
        target = targets[0] if targets and isinstance(targets[0], str) else ""
    return tidy_path(target) if target.startswith("/") else short(target)


# ---- session logs

def claude_roots():
    return [home / "projects" for home in homes("claude", "CLAUDE_CONFIG_DIR", Path.home() / ".claude")]


def codex_roots():
    roots = []
    for home in homes("codex", "CODEX_HOME", Path.home() / ".codex"):
        roots += [home / "sessions", home / "archived_sessions"]
    return roots


def inside(path, roots):
    try:
        real = path.resolve()
    except OSError:
        return False
    for root in roots:
        try:
            real.relative_to(root.resolve())
            return True
        except (OSError, ValueError):
            continue
    return False


def transcript_of(event):
    """The session log an event came from: the path Claude Code handed the hook,
    if it's inside a known log folder, else found by session id."""
    agent = event.get("agent")
    if agent not in ("claude", "codex"):
        return None                    # Deckard doesn't read other agents' session logs
    session = str(event.get("session") or "")
    roots = claude_roots() if agent == "claude" else codex_roots()
    given = event.get("transcript")
    if isinstance(given, str) and given.endswith(".jsonl"):
        path = Path(given)
        if path.is_file() and inside(path, roots):
            return path
    if not re.fullmatch(r"[A-Za-z0-9_-]{8,80}", session):
        return None
    for root in roots:
        if not root.is_dir():
            continue
        pattern = f"{session}.jsonl" if agent == "claude" else f"*{session}*.jsonl"
        for path in root.rglob(pattern):
            return path
    return None


def summarize(tool_input):
    """A tool call's input as one short line: its path, command or query."""
    if isinstance(tool_input, str):
        try:
            tool_input = json.loads(tool_input)
        except ValueError:
            return short(tool_input) or ""
    if isinstance(tool_input, dict):
        for key in SUMMARY_KEYS:
            value = tool_input.get(key)
            if isinstance(value, list):
                value = " ".join(str(v) for v in value)
            if isinstance(value, str) and value:
                return tidy_path(value) if value.startswith("/") else short(" ".join(value.split()))
        if isinstance(tool_input.get("input"), str):     # apply_patch
            m = re.search(r"^\*\*\* (?:Add|Update|Delete) File: (.+)$", tool_input["input"], re.M)
            if m:
                return tidy_path(m.group(1).strip()) if m.group(1).startswith("/") else short(m.group(1).strip())
    try:
        return short(json.dumps(tool_input))[:120]
    except (TypeError, ValueError):
        return ""


def session_entries(agent, path):
    """The log's tool calls and assistant messages in order, and each call's
    result: [{ts, kind, name, text, id}], {id: (is_error, text)}."""
    entries, results = [], {}
    for entry in lines(path, b'"'):
        if not isinstance(entry, dict):
            continue
        stamp = parse_time(entry.get("timestamp"))
        if agent == "claude":
            message = entry.get("message") if isinstance(entry.get("message"), dict) else {}
            content = message.get("content")
            if not isinstance(content, list):
                continue
            for block in content:
                if not isinstance(block, dict):
                    continue
                if entry.get("type") == "assistant" and block.get("type") == "tool_use":
                    entries.append({"ts": stamp, "kind": "tool", "name": clean_name(block.get("name")),
                                    "text": summarize(block.get("input")), "id": str(block.get("id") or "")})
                elif entry.get("type") == "assistant" and block.get("type") == "text" and str(block.get("text") or "").strip():
                    entries.append({"ts": stamp, "kind": "message", "name": "message",
                                    "text": printable(" ".join(str(block["text"]).split()), 300), "id": ""})
                elif entry.get("type") == "user" and block.get("type") == "tool_result":
                    text = block.get("content")
                    if isinstance(text, list):
                        text = " ".join(str(c.get("text", "")) for c in text if isinstance(c, dict))
                    results[str(block.get("tool_use_id") or "")] = (bool(block.get("is_error")), str(text or "")[:500])
        else:
            payload = entry.get("payload") if isinstance(entry.get("payload"), dict) else {}
            kind = payload.get("type")
            if entry.get("type") != "response_item":
                continue
            if kind in CODEX_CALL_TYPES:
                name = CODEX_CALL_TYPES[kind] or clean_name(payload.get("name"), kind)
                args = payload.get("arguments", payload.get("input", payload.get("action")))
                entries.append({"ts": stamp, "kind": "tool", "name": name, "text": summarize(args),
                                "id": str(payload.get("call_id") or payload.get("id") or "")})
            elif kind == "message" and payload.get("role") == "assistant":
                parts = payload.get("content") if isinstance(payload.get("content"), list) else []
                text = " ".join(str(p.get("text", "")) for p in parts if isinstance(p, dict))
                if text.strip():
                    entries.append({"ts": stamp, "kind": "message", "name": "message",
                                    "text": printable(" ".join(text.split()), 300), "id": ""})
            elif kind in ("function_call_output", "custom_tool_call_output"):
                output = payload.get("output")
                results[str(payload.get("call_id") or "")] = (False, str(output or "")[:500])
    return entries, results


def find_call(entries, event):
    """Index of the logged call the event is about: by the tool call's id, else
    the nearest call of the same tool within a minute."""
    use_id = str(event.get("toolUseId") or "")
    if use_id:
        for i, e in enumerate(entries):
            if e["kind"] == "tool" and e["id"] == use_id:
                return i
    ts = event["ts"] / 1000
    best, gap = None, 60.0
    for i, e in enumerate(entries):
        if e["kind"] == "tool" and e["ts"] is not None and e["name"] == event.get("tool") and abs(e["ts"] - ts) < gap:
            best, gap = i, abs(e["ts"] - ts)
    return best


def resolution(event, cache):
    """What came of the call: stopped, went ahead, or for an ask what the person
    answered, read from the session log when the log shows it."""
    outcome = event["outcome"]
    if outcome == "block":
        return "stopped"
    if outcome == "flag":
        return "wentAhead"
    path = transcript_of(event)
    if path is None:
        return "unknown"
    if path not in cache:
        cache[path] = session_entries(event.get("agent"), path)
    entries, results = cache[path]
    i = find_call(entries, event)
    if i is None:
        return "unknown"
    result = results.get(entries[i]["id"])
    if result is None:
        return "pending" if time.time() - event["ts"] / 1000 < 600 else "unknown"
    is_error, text = result
    return "denied" if is_error and DENIED.search(text) else "allowed"


def event_agent(event):
    """claude, codex, or the name of another agent the guard is installed in."""
    agent = event.get("agent")
    return agent if agent in ("claude", "codex") else short(event.get("agentName"), 40) or "other"


def guarded_item(event, cache):
    tool = clean_name(event.get("tool"))
    return {
        "id": event["id"],
        "ts": int(event["ts"]),
        "agent": event_agent(event),
        "tool": tool,
        "category": event["category"] if event.get("category") in CATEGORIES else category(tool),
        "outcome": event["outcome"],
        "target": target_of(event),
        "rule": rule_of(event),
        "resolution": resolution(event, cache),
    }


def guard_summary(window):
    """Per agent: counts, the share of each bucket and tool; overall: the list
    of guarded actions, newest first, and hits per rule pattern."""
    per_agent, items, hits, builtin_hits = {}, [], {}, 0
    cache = {}
    for event in read_events(window.since):
        agent = per_agent.setdefault(str(event.get("agent")), {
            "block": 0, "ask": 0, "flag": 0, "hourly": [0] * window.buckets, "tools": {}})
        agent[event["outcome"]] += 1
        agent["hourly"][window.bucket(event["ts"] / 1000)] += 1
        tool = clean_name(event.get("tool"))
        agent["tools"][tool] = agent["tools"].get(tool, 0) + 1
        rule = rule_of(event)
        if rule["builtin"]:
            builtin_hits += 1
        for pattern in event.get("rules") if isinstance(event.get("rules"), list) else []:
            key = short(pattern) or ""
            hits[key] = hits.get(key, 0) + 1
        items.append(event)
    items = sorted(items, key=lambda e: -e["ts"])[:MAX_GUARDED]
    return per_agent, [guarded_item(e, cache) for e in items], hits, builtin_hits


def event_detail(event_id):
    """Everything the detail view shows for one guarded action."""
    if not EVENT_ID.match(event_id or ""):
        return {"error": "Unknown action."}
    event = next((e for e in read_events(0) if e["id"] == event_id), None)
    if event is None:
        return {"error": "That action is no longer in the guard's log."}
    cache = {}
    item = guarded_item(event, cache)
    tool_input = event.get("input") if isinstance(event.get("input"), (dict, list, str)) else None
    detail = {
        "event": item,
        "input": json.dumps(tool_input, indent=2)[:8000] if tool_input is not None else "",
        "cwd": tidy_path(event.get("cwd")) if isinstance(event.get("cwd"), str) and event.get("cwd") else "",
        "mode": short(event.get("mode")) or "",
        "session": None,
        "around": [],
        "log": "",
    }
    path = transcript_of(event)
    if path is None:
        return detail
    if path not in cache:
        cache[path] = session_entries(event.get("agent"), path)
    entries, results = cache[path]
    detail["log"] = tidy_path(path)
    detail["logPath"] = str(path)
    stamps = [e["ts"] for e in entries if e["ts"] is not None]
    ts = event["ts"] / 1000
    detail["session"] = {
        "started": int(min(stamps) * 1000) if stamps else None,
        "actions": sum(1 for e in entries if e["kind"] == "tool" and e["ts"] is not None and e["ts"] <= ts + 1),
    }
    i = find_call(entries, event)
    if i is not None:
        for j in range(max(0, i - 3), min(len(entries), i + 4)):
            e = entries[j]
            detail["around"].append({"ts": int(e["ts"] * 1000) if e["ts"] else None, "kind": e["kind"],
                                     "name": e["name"], "text": e["text"], "current": j == i})
    return detail


# ------------------------------------------------------------------ live feed
#
# The newest tool calls across agents, newest first. Only the ends of the most
# recently written logs are read, so this stays cheap enough to run every few
# seconds while the window is open.

MAX_LIVE = 200
LIVE_TAIL = 2 * 1024 * 1024     # first read from the end of each log, doubled as needed
LIVE_MAX_TAIL = 64 * 1024 * 1024
LIVE_HOURS = 24
BIG_LINE = 64 * 1024            # result lines bigger than this (screenshots) aren't parsed whole
RESULT_ID = re.compile(rb'"tool_use_id":\s*"([^"]{1,200})"')
RESULT_ERROR = re.compile(rb'"is_error":\s*true')
LIVE_NEEDLES = {"claude": (b'"tool_use"', b'"tool_result"'),
                "codex": (b'_call"', b'_output"', b'"turn_context"')}


def tail_lines(path, agent, limit, needles=None):
    """The lines of the last `limit` bytes of a log that can hold a tool call
    or its result, and whether that reached the start of the file. Big Claude
    result lines become a stub with just the id and the error flag."""
    try:
        with open(path, "rb") as handle:
            size = handle.seek(0, 2)
            handle.seek(max(0, size - limit))
            if size > limit:
                handle.readline()               # drop the partial first line
            data = handle.read()
    except OSError:
        return [], True
    needles = needles or LIVE_NEEDLES[agent]
    out = []
    for raw in data.splitlines():
        if len(raw) > MAX_LINE or not any(n in raw for n in needles):
            continue
        if agent == "claude" and len(raw) > BIG_LINE and b'"tool_use"' not in raw:
            ident = RESULT_ID.search(raw)
            if ident:
                out.append({"type": "user", "message": {"content": [{
                    "type": "tool_result", "tool_use_id": ident.group(1).decode("utf-8", "replace"),
                    "is_error": bool(RESULT_ERROR.search(raw))}]}})
            continue
        try:
            out.append(json.loads(raw))
        except (ValueError, UnicodeDecodeError):
            continue
    return out, size <= limit


def codex_cwd(path):
    """A Codex log's working folder, from its first line (session_meta)."""
    try:
        with open(path, "rb") as handle:
            first = json.loads(handle.readline(MAX_LINE))
    except (OSError, ValueError, UnicodeDecodeError):
        return ""
    payload = first.get("payload") if isinstance(first, dict) else None
    return payload.get("cwd", "") if isinstance(payload, dict) and isinstance(payload.get("cwd"), str) else ""


def live_entries(agent, path, since):
    """Tool calls in the end of one log back to `since`: [{id, ts, tool, text,
    cwd, session}], and each finished call's result {id: is_error}. Reads
    further back, doubling, until it reaches `since` or the file's start."""
    limit = LIVE_TAIL
    while True:
        entries, whole = tail_lines(path, agent, limit)
        calls, results = parse_live(agent, path, entries)
        stamps = [c["ts"] for c in calls if c["ts"] is not None]
        if whole or limit >= LIVE_MAX_TAIL or (stamps and min(stamps) <= since):
            return calls, results
        limit *= 2


def parse_live(agent, path, entries):
    calls, results = [], {}
    cwd = codex_cwd(path) if agent == "codex" else ""
    for entry in entries:
        if not isinstance(entry, dict):
            continue
        stamp = parse_time(entry.get("timestamp"))
        if agent == "claude":
            message = entry.get("message") if isinstance(entry.get("message"), dict) else {}
            content = message.get("content")
            if not isinstance(content, list):
                continue
            for block in content:
                if not isinstance(block, dict):
                    continue
                if entry.get("type") == "assistant" and block.get("type") == "tool_use":
                    calls.append({"id": str(block.get("id") or ""), "ts": stamp, "tool": clean_name(block.get("name")),
                                  "text": summarize(block.get("input")), "cwd": str(entry.get("cwd") or ""),
                                  "session": str(entry.get("sessionId") or path.stem)})
                elif entry.get("type") == "user" and block.get("type") == "tool_result":
                    results[str(block.get("tool_use_id") or "")] = bool(block.get("is_error"))
        else:
            payload = entry.get("payload") if isinstance(entry.get("payload"), dict) else {}
            kind = payload.get("type")
            if entry.get("type") == "turn_context" and isinstance(payload.get("cwd"), str):
                cwd = payload["cwd"]
            if entry.get("type") != "response_item":
                continue
            if kind in CODEX_CALL_TYPES:
                args = payload.get("arguments", payload.get("input", payload.get("action")))
                calls.append({"id": str(payload.get("call_id") or payload.get("id") or ""), "ts": stamp,
                              "tool": CODEX_CALL_TYPES[kind] or clean_name(payload.get("name"), kind),
                              "text": summarize(args), "cwd": cwd, "session": path.stem})
                if kind in ("web_search_call", "image_generation_call", "tool_search_call"):
                    results[calls[-1]["id"]] = False     # these have no separate output item
            elif kind in ("function_call_output", "custom_tool_call_output", "local_shell_call_output"):
                output = payload.get("output")
                failed = False
                if isinstance(output, str) and output.startswith("{"):
                    try:
                        meta = json.loads(output).get("metadata") or {}
                        failed = isinstance(meta, dict) and meta.get("exit_code") not in (0, None)
                    except (ValueError, AttributeError):
                        pass
                results[str(payload.get("call_id") or "")] = failed
    return calls, results


AGENT_DAYS = 30                 # how far back --live --agent looks for that agent's log


def agent_id(agent, path):
    """The id the swarm and agent lists give the agent that wrote a log."""
    if agent == "claude":
        if path.parent.name == "subagents":
            return "claude:agent:" + (path.stem[len("agent-"):] if path.stem.startswith("agent-") else path.stem)
        return "claude:" + path.stem
    return "codex:" + str(codex_meta(path).get("id") or path.stem)


# The guard's hook keeps a line for each call of the other agents it is in.
OTHER_AGENT = re.compile(r"[a-z0-9][a-z0-9-]{0,39}\Z")


def governed_calls(since, only=None):
    """Their calls after `since`, oldest first, as {ts (seconds), id, agent,
    name, node, tool, category, text, cwd, session, process, outcome}. `only`:
    an agent, or one of its sessions."""
    out = []
    for path in (GUARD_STATE / "calls.jsonl.1", GUARD_STATE / "calls.jsonl"):
        for call in lines(path, b'"agent"') if path.exists() else []:
            if not isinstance(call, dict) or not isinstance(call.get("ts"), (int, float)) or call["ts"] / 1000 < since:
                continue
            agent = str(call.get("agent"))
            if agent in ("claude", "codex") or not OTHER_AGENT.match(agent) or not EVENT_ID.match(str(call.get("id"))):
                continue
            process = call.get("process")
            process = (process[0], str(process[1])) if isinstance(process, list) and len(process) == 2 and \
                isinstance(process[0], int) and process[0] > 1 else None
            session = str(call.get("session") or "") or (str(process[0]) if process else "all")
            node = short(agent + ":" + session, 120)
            if only and only not in (agent, node):
                continue
            out.append({"ts": call["ts"] / 1000, "id": call["id"], "agent": agent, "name": clean_name(call.get("agentName"), agent),
                        "node": node, "tool": clean_name(call.get("tool")),
                        "category": call["category"] if call.get("category") in CATEGORIES else "other",
                        "text": str(call.get("text") or ""), "cwd": str(call.get("cwd") or ""), "session": session,
                        "process": process, "outcome": call["outcome"] if call.get("outcome") in OUTCOMES else ""})
    return out


def alive(processes):
    """Which of these (pid, when it started) are still running."""
    if Path("/proc/self/stat").exists():
        def start(pid):
            try:
                return Path("/proc/%d/stat" % pid).read_text().rsplit(")", 1)[1].split()[19]
            except (OSError, IndexError):
                return None
        return {p for p in processes if start(p[0]) == p[1]}
    if not processes:
        return set()
    try:
        listed = subprocess.run(["/bin/ps", "-o", "pid=,lstart=", "-p", ",".join(str(p[0]) for p in processes)],
                                env={"LC_ALL": "C"}, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=4)
    except (OSError, subprocess.SubprocessError):
        return set()
    rows = (line.split(None, 1) for line in listed.stdout.decode("utf-8", "replace").splitlines())
    now = {(int(r[0]), " ".join(r[1].split())) for r in rows if len(r) == 2}
    return processes & now


def governed_nodes(since):
    """One node per session of those agents, in the shape swarm() gives."""
    now, nodes, process_of = time.time(), {}, {}
    for call in governed_calls(since):
        n = nodes.setdefault(call["node"], {
            "id": call["node"], "agent": call["agent"], "kind": "session", "label": "", "detail": "", "model": "",
            "project": "", "parent": "", "firstTs": int(call["ts"] * 1000), "calls": 0, "finished": False, "messages": 0})
        n["calls"] += 1
        n["lastTs"] = int(call["ts"] * 1000)
        if call["cwd"].startswith("/"):
            n["project"] = tidy_path(call["cwd"])
        n["label"] = short(n["project"].rstrip("/").split("/")[-1] or call["name"], 80)
        process_of[call["node"]] = call["process"]
    living = alive({p for p in process_of.values() if p})
    taken = set()
    for n in sorted(nodes.values(), key=lambda n: -n["lastTs"]):
        process, recent = process_of[n["id"]], now - n["lastTs"] / 1000 < SWARM_ACTIVE
        # One process can go through many sessions: its latest is the open one.
        n["running"] = (process in living and (process not in taken or recent)) if process else recent
        n["active"] = n["running"] and recent
        taken.add(process)
    return sorted(nodes.values(), key=lambda n: -n["lastTs"])[:MAX_AGENTS]


def live_calls(limit=MAX_LIVE, only=None):
    """The newest tool calls across agents, or of `only`: one agent's id, or a
    harness (claude, codex or another agent the guard is in)."""
    now = time.time()
    since = now - (AGENT_DAYS * 86400 if only else LIVE_HOURS * 3600)
    logs = [("claude", p) for p in recent_jsonl(claude_roots(), since)] + \
           [("codex", p) for p in recent_jsonl(codex_roots(), since)]
    others = governed_calls(since, only)[-limit:] if not only or only.split(":")[0] not in ("claude", "codex") else []
    if only and only.split(":")[0] not in ("claude", "codex"):
        logs = []
    elif only in ("claude", "codex"):
        logs = [(a, p) for a, p in logs if a == only]
    elif only:
        # Claude Code ids name their file; Codex ones are read from each log.
        if only.startswith("claude:"):
            logs = [(a, p) for a, p in logs if a == "claude" and agent_id(a, p) == only]
        else:
            logs = [(a, p) for a, p in logs if a == "codex" and only.endswith(p.stem[-36:]) and agent_id(a, p) == only]
        since = 0
    stamped = []
    for agent, path in logs:
        try:
            stamped.append((path.stat().st_mtime, agent, path))
        except OSError:
            continue
    stamped.sort(key=lambda t: -t[0])

    calls, seen = [], set()
    for mtime, agent, path in stamped:
        # Logs are newest first: once enough calls are newer than this whole
        # log, nothing in it or older ones can make the list.
        cutoff = sorted((c["ts"] for c in calls), reverse=True)[limit - 1] if len(calls) >= limit else since
        if mtime < cutoff:
            break
        entries, results = live_entries(agent, path, cutoff)
        for call in entries:
            if call["ts"] is None or call["ts"] < since or not call["id"] or call["id"] in seen:
                continue
            seen.add(call["id"])
            if call["id"] in results:
                call["status"] = "failed" if results[call["id"]] else "done"
            else:
                # A call that never got an answer is running, unless it's old.
                call["status"] = "running" if now - call["ts"] < 1800 else "unknown"
            call["agent"] = agent
            call["agentId"] = path
            calls.append(call)
    calls.sort(key=lambda c: -c["ts"])
    calls = calls[:limit]
    ids = {}
    if only and calls:
        since = min(c["ts"] for c in calls)

    # What the guard did with any of them: by the tool call's id, else the same
    # session and tool within a few seconds.
    events = read_events(since - 60)
    by_use = {str(e.get("toolUseId")): e for e in events if e.get("toolUseId")}
    by_session = {}
    for e in events:
        by_session.setdefault((str(e.get("session") or ""), clean_name(e.get("tool"))), []).append(e)
    out = []
    for call in calls:
        event = by_use.get(call["id"])
        if event is None:
            for e in by_session.get((call["session"], call["tool"]), []):
                if abs(e["ts"] / 1000 - call["ts"]) < 5:
                    event = e
                    break
        guard = None
        if event is not None:
            rule = rule_of(event)
            guard = {"outcome": event["outcome"], "event": event["id"], "rule": rule["name"] or rule["pattern"]}
            if event["outcome"] == "block":
                call["status"] = "blocked"
        out.append({
            "id": short(call["id"], 80),
            "ts": int(call["ts"] * 1000),
            "agent": call["agent"],
            "tool": call["tool"],
            "category": category(call["tool"]),
            "text": call["text"],
            "project": tidy_path(call["cwd"]) if call["cwd"].startswith("/") else "",
            "session": short(call["session"], 80),
            "status": call["status"],
            "agentId": short(ids.setdefault(call["agentId"], agent_id(call["agent"], call["agentId"])), 120),
            "guard": guard,
        })
    events = {e["id"]: e for e in read_events(others[0]["ts"] - 60)} if any(c["outcome"] for c in others) else {}
    for call in others:
        event = events.get(call["id"])
        rule = rule_of(event) if event else {}
        out.append({
            "id": call["agent"] + ":" + call["id"], "ts": int(call["ts"] * 1000), "agent": call["agent"], "agentName": call["name"],
            "tool": call["tool"], "category": call["category"],
            "text": tidy_path(call["text"]) if call["text"].startswith("/") else short(call["text"]) or "",
            "project": tidy_path(call["cwd"]) if call["cwd"].startswith("/") else "", "session": call["session"],
            # The hook sees a call only before it runs, so how it went isn't known.
            "status": "blocked" if call["outcome"] == "block" else "allowed", "agentId": call["node"],
            "guard": {"outcome": call["outcome"], "event": event["id"] if event else "",
                      "rule": rule.get("name") or rule.get("pattern") or ""} if call["outcome"] else None,
        })
    out.sort(key=lambda c: -c["ts"])
    return {"generatedAt": int(now * 1000), "calls": out[:limit]}


# ------------------------------------------------------------------ swarm
#
# Which agents ran lately and how they talked to each other: a Claude Code
# session starting or messaging a subagent, a subagent handing its report
# back, Codex threads and their subagents, and one agent running the other
# (`codex exec`, `claude -p`). Read from the same logs:
#   Claude Code  <project>/<session>.jsonl and <project>/<session>/subagents/
#                agent-<id>.jsonl, whose agent-<id>.meta.json names the call
#                that started it (toolUseId), its type and its description
#   Codex        session_meta: source.subagent and parent_thread_id

MAX_SWARM_NODES = 60
MAX_AGENTS = 300
MAX_EDGE_EVENTS = 30
SWARM_ACTIVE = 90               # seconds since its last call for a node to count as working
SWARM_QUIET = 15 * 60           # a subagent silent this long is over, even if its log doesn't say so
SPAWN_TOOLS = {"Agent", "Task"}
# The program where a shell command starts: at the start or after ; & | ( $(
# or a newline, past env/timeout wrappers and VAR=value assignments.
COMMAND_START = r"(?:^|[;&|(\n]|\$\()\s*(?:(?:env|timeout|nice|nohup|command|time)\s+(?:-\S+\s+|\d+\S*\s+)*)*(?:\w+=\S*\s+)*(?:\S*/)?"
CODEX_RUN = re.compile(COMMAND_START + r"codex(?:\s+-{1,2}[\w-]+(?:[= ]\S+)?)*\s+(?:exec|e)\b")
CLAUDE_RUN = re.compile(COMMAND_START + r"claude\b[^;&|\n]*?\s(?:-p|--print)\b")
HEREDOC = re.compile(r"<<-?\s*(['\"]?)(\w+)\1[^\n]*\n.*?(?:\n\s*\2\s*(?:\n|$)|$)", re.S)
QUOTED = re.compile(r"'[^']*'|\"(?:[^\"\\]|\\.)*\"")


def runs_agent(command, pattern):
    """Whether a shell command runs that agent, not just mentions it: heredoc
    bodies and quoted text are data."""
    if not command or len(command) > 100_000:
        return False
    return bool(pattern.search(QUOTED.sub("''", HEREDOC.sub("\n", command))))
SWARM_NEEDLES = {"claude": (b'"tool_use"', b'"tool_result"'),
                 "codex": (b'_call"', b'_output"', b'"turn_context"', b'"task_complete"')}


def window_entries(agent, path, since):
    """The parsed lines of a log back to `since` (or its start), reading the
    end first and further back as needed."""
    limit = LIVE_TAIL
    while True:
        entries, whole = tail_lines(path, agent, limit, SWARM_NEEDLES[agent])
        stamps = [parse_time(e.get("timestamp")) for e in entries if isinstance(e, dict)]
        stamps = [t for t in stamps if t is not None]
        if whole or limit >= LIVE_MAX_TAIL or (stamps and min(stamps) <= since):
            return entries
        limit *= 2


def interrupted(path):
    """Whether a Claude Code subagent was stopped: its log then ends with an
    interruption, and nothing marks it finished. Resuming it adds more lines."""
    try:
        with open(path, "rb") as handle:
            handle.seek(max(0, handle.seek(0, 2) - LIVE_TAIL))
            tail = handle.read().splitlines()
    except OSError:
        return False
    for raw in reversed(tail):
        try:
            entry = json.loads(raw)
        except (ValueError, UnicodeDecodeError):
            continue
        if not isinstance(entry, dict) or entry.get("type") not in ("user", "assistant"):
            continue
        message = entry.get("message") if isinstance(entry.get("message"), dict) else {}
        content = message.get("content")
        last = content[-1] if isinstance(content, list) and content else content
        text = last.get("text") if isinstance(last, dict) else last
        return entry["type"] == "user" and isinstance(text, str) and text.startswith("[Request interrupted by user")
    return False


def codex_meta(path):
    try:
        with open(path, "rb") as handle:
            first = json.loads(handle.readline(MAX_LINE))
    except (OSError, ValueError, UnicodeDecodeError):
        return {}
    payload = first.get("payload") if isinstance(first, dict) else None
    return payload if isinstance(payload, dict) else {}


def input_text(value, *keys):
    if isinstance(value, str):
        try:
            value = json.loads(value)
        except ValueError:
            return value
    if not isinstance(value, dict):
        return ""
    for key in keys:
        if isinstance(value.get(key), str):
            return value[key]
    return ""


def read_claude_log(path, since):
    """Tool calls in the window [{id, ts, tool, input}], each call's result
    time {id: ts}, the working folder and how the session was started."""
    calls, results, cwd, entrypoint = [], {}, "", ""
    for entry in window_entries("claude", path, since):
        if not isinstance(entry, dict):
            continue
        stamp = parse_time(entry.get("timestamp"))
        cwd = str(entry.get("cwd") or cwd)
        entrypoint = str(entry.get("entrypoint") or entrypoint)
        message = entry.get("message") if isinstance(entry.get("message"), dict) else {}
        content = message.get("content")
        if not isinstance(content, list) or stamp is None:
            continue
        for block in content:
            if not isinstance(block, dict):
                continue
            if block.get("type") == "tool_use":
                calls.append({"id": str(block.get("id") or ""), "ts": stamp, "tool": clean_name(block.get("name")),
                              "input": block.get("input")})
            elif block.get("type") == "tool_result":
                results[str(block.get("tool_use_id") or "")] = stamp
    return calls, results, cwd, entrypoint


def read_codex_log(path, since):
    calls, results, cwd, done = [], {}, "", None
    for entry in window_entries("codex", path, since):
        if not isinstance(entry, dict):
            continue
        stamp = parse_time(entry.get("timestamp"))
        payload = entry.get("payload") if isinstance(entry.get("payload"), dict) else {}
        kind = payload.get("type")
        if entry.get("type") == "turn_context" and isinstance(payload.get("cwd"), str):
            cwd = payload["cwd"]
        if stamp is None:
            continue
        if kind == "task_complete":
            done = stamp
        if entry.get("type") != "response_item":
            continue
        if kind in CODEX_CALL_TYPES:
            calls.append({"id": str(payload.get("call_id") or payload.get("id") or ""), "ts": stamp,
                          "tool": CODEX_CALL_TYPES[kind] or clean_name(payload.get("name"), kind),
                          "input": payload.get("arguments", payload.get("input", payload.get("action")))})
        elif kind in ("function_call_output", "custom_tool_call_output", "local_shell_call_output"):
            results[str(payload.get("call_id") or "")] = stamp
    return calls, results, cwd, done


def swarm(minutes, max_nodes=MAX_SWARM_NODES):
    now = time.time()
    since = now - minutes * 60
    nodes, edges = {}, {}

    def node(ident, **fields):
        n = nodes.setdefault(ident, {"id": ident, "agent": "other", "kind": "session", "label": "", "detail": "",
                                     "model": "", "project": "", "parent": "", "firstTs": None, "lastTs": None,
                                     "calls": 0, "finished": False})
        for key, value in fields.items():
            if value not in (None, ""):
                n[key] = value
        return n

    def seen(n, ts):
        if ts is None:
            return
        n["firstTs"] = ts if n["firstTs"] is None else min(n["firstTs"], ts)
        n["lastTs"] = ts if n["lastTs"] is None else max(n["lastTs"], ts)

    def message(source, target, kind, ts, direction, text):
        """One message along the edge source -> target: "out" from source to
        target, "back" from target to source."""
        if ts is None or ts < since:
            return
        edge = edges.setdefault((source, target), {"from": source, "to": target, "kind": kind, "events": []})
        edge["events"].append({"ts": ts, "dir": direction, "text": short(" ".join(str(text or "").split()), 160) or ""})

    spawns = {}      # Agent tool call id -> (node id, ts, result ts, input)
    runs = []        # (caller node, agent run, call)
    sends = []       # (node id, call) for SendMessage

    for path in recent_jsonl(claude_roots(), since):
        calls, results, cwd, entrypoint = read_claude_log(path, since)
        if path.parent.name == "subagents":
            agent_id = path.stem[len("agent-"):] if path.stem.startswith("agent-") else path.stem
            meta = read_json(path.with_name(path.stem + ".meta.json")) or {}
            n = node("claude:agent:" + agent_id, agent="claude", kind="subagent",
                     label=clean_name(meta.get("agentType"), "subagent"), detail=short(meta.get("description"), 160),
                     model=short(meta.get("model"), 60), project=tidy_path(cwd) if cwd.startswith("/") else "",
                     finished=bool(meta.get("finished")))
            n["spawnedBy"] = str(meta.get("toolUseId") or "")
            n["session"] = "claude:" + path.parent.parent.name
            n["stopped"] = interrupted(path)
        else:
            n = node("claude:" + path.stem, agent="claude", project=tidy_path(cwd) if cwd.startswith("/") else "")
            n["entrypoint"] = entrypoint
        for call in calls:
            if call["ts"] < since:
                continue
            n["calls"] += 1
            seen(n, call["ts"])
            if call["tool"] in SPAWN_TOOLS:
                spawns[call["id"]] = (n["id"], call["ts"], results.get(call["id"]), call["input"])
            elif call["tool"] == "SendMessage":
                sends.append((n["id"], call))
            elif call["tool"] == "SubagentHandback" and n["kind"] == "subagent":
                n.setdefault("handbacks", []).append((call["ts"], input_text(call["input"], "message")))
            else:
                command = input_text(call["input"], "command", "cmd")
                if runs_agent(command, CODEX_RUN):
                    runs.append((n["id"], "codex", call, results.get(call["id"]), command))
        if n["lastTs"] is None:
            seen(n, min(now, path.stat().st_mtime))

    codex_threads = {}
    for path in recent_jsonl(codex_roots(), since):
        meta = codex_meta(path)
        ident = "codex:" + str(meta.get("id") or path.stem)
        calls, results, cwd, done = read_codex_log(path, since)
        source = meta.get("source")
        sub = source.get("subagent") if isinstance(source, dict) else None
        kind = "subagent" if sub else "session"
        label = ""
        if isinstance(sub, dict):
            label = clean_name(next(iter(sub.values()), "") if sub else "", "subagent")
        elif isinstance(sub, str):
            label = clean_name(sub, "subagent")
        cwd = cwd or str(meta.get("cwd") or "")
        n = node(ident, agent="codex", kind=kind, label=label, project=tidy_path(cwd) if cwd.startswith("/") else "",
                 finished=done is not None and (not calls or done >= max(c["ts"] for c in calls)))
        n["originator"] = str(meta.get("originator") or "")
        n["startTs"] = parse_time(meta.get("timestamp"))
        if meta.get("parent_thread_id"):
            n["parentThread"] = "codex:" + str(meta["parent_thread_id"])
        for call in calls:
            if call["ts"] < since:
                continue
            n["calls"] += 1
            seen(n, call["ts"])
            text = input_text(call["input"], "cmd", "command") or (call["input"] if isinstance(call["input"], str) else "")
            if runs_agent(text, CLAUDE_RUN):
                runs.append((ident, "claude", call, results.get(call["id"]), text))
        if n["lastTs"] is None:
            seen(n, min(now, path.stat().st_mtime))
        codex_threads[ident] = n

    # Claude Code subagents: started by an Agent call, messaged with
    # SendMessage, reporting back with SubagentHandback.
    for n in list(nodes.values()):
        if n["agent"] != "claude" or n["kind"] != "subagent":
            continue
        spawn = spawns.get(n.get("spawnedBy", ""))
        parent = spawn[0] if spawn else n["session"]
        if parent not in nodes:
            node(parent, agent="claude", label="")
        n["parent"] = parent
        if spawn:
            message(parent, n["id"], "agent", spawn[1], "out", input_text(spawn[3], "description", "prompt"))
        handbacks = n.get("handbacks") or []
        for ts, text in handbacks:
            message(parent, n["id"], "agent", ts, "back", text)
        if spawn and not handbacks and spawn[2] is not None and n["finished"] and \
                input_text(spawn[3], "run_in_background") != "true":
            message(parent, n["id"], "agent", spawn[2], "back", "")
    by_agent_id = {n["id"][len("claude:agent:"):]: n["id"] for n in nodes.values() if n["id"].startswith("claude:agent:")}
    for sender, call in sends:
        target = by_agent_id.get(input_text(call["input"], "to", "recipient"))
        if target:
            parent = nodes[target]["parent"] or sender
            direction = "out" if sender == parent else "back"
            message(parent, target, "agent", call["ts"], direction,
                    input_text(call["input"], "summary") or input_text(call["input"], "message", "content"))

    # Codex subagents: started when their thread began, back when it finished.
    for n in codex_threads.values():
        parent = n.get("parentThread")
        if not parent:
            continue
        if parent not in nodes:
            node(parent, agent="codex")
        n["parent"] = parent
        message(parent, n["id"], "agent", n.get("startTs") or n["firstTs"], "out", n["label"])
        if n["finished"]:
            message(parent, n["id"], "agent", n["lastTs"], "back", "")

    # One agent running the other: link to the session it started when one
    # began during the call, else to a node for that run alone.
    for caller, target_agent, call, result_ts, command in runs:
        end = result_ts if result_ts is not None else now
        target = None
        for n in nodes.values():
            if n["agent"] != target_agent or n["kind"] != "session" or n["parent"] or n["id"] == caller:
                continue
            start = n.get("startTs") if target_agent == "codex" else n["firstTs"]
            launched = n.get("originator", "").startswith("codex_exec") or n.get("originator") == "codex_exec" \
                if target_agent == "codex" else n.get("entrypoint") in ("sdk-cli", "cli")
            if start is not None and call["ts"] - 2 <= start <= end + 2 and (launched or target_agent == "claude"):
                target = n["id"]
                break
        if target is None:
            target = node("%s:run:%s" % (target_agent, call["id"]), agent=target_agent, kind="run",
                          label="codex exec" if target_agent == "codex" else "claude -p",
                          finished=result_ts is not None)["id"]
            seen(nodes[target], call["ts"])
            seen(nodes[target], result_ts)
        nodes[target]["parent"] = nodes[target]["parent"] or caller
        message(caller, target, "run", call["ts"], "out", command)
        if result_ts is not None:
            message(caller, target, "run", result_ts, "back", "")

    # Labels for sessions: their project folder.
    for n in nodes.values():
        if not n["label"]:
            folder = n["project"].rstrip("/").split("/")[-1] if n["project"] else ""
            n["label"] = folder or ("Claude Code" if n["agent"] == "claude" else "Codex")
        # Stopped is over too, but only now: it sent no reply to draw above.
        n["finished"] = n["finished"] or n.get("stopped", False)
        n["active"] = not n["finished"] and n["lastTs"] is not None and now - n["lastTs"] < SWARM_ACTIVE

    # Keep the most recent nodes, plus every ancestor of a kept one.
    ranked = sorted(nodes.values(), key=lambda n: -(n["lastTs"] or 0))
    keep = set()
    for n in ranked:
        if len(keep) >= max_nodes:
            break
        chain = n
        while chain and chain["id"] not in keep:
            keep.add(chain["id"])
            chain = nodes.get(chain["parent"])

    out_nodes = []
    for n in ranked:
        if n["id"] not in keep:
            continue
        out_nodes.append({
            "id": short(n["id"], 120), "agent": n["agent"], "kind": n["kind"], "label": short(n["label"], 80),
            "detail": n["detail"] or "", "model": n["model"] or "", "project": n["project"] or "",
            "parent": short(n["parent"], 120) if n["parent"] in keep else "",
            "firstTs": int((n["firstTs"] or now) * 1000), "lastTs": int((n["lastTs"] or now) * 1000),
            "calls": n["calls"], "active": n["active"], "finished": n["finished"],
        })
    out_edges = []
    for (source, target), edge in edges.items():
        if source not in keep or target not in keep:
            continue
        events = sorted(edge["events"], key=lambda e: e["ts"])[-MAX_EDGE_EVENTS:]
        out_edges.append({"from": short(source, 120), "to": short(target, 120), "kind": edge["kind"],
                          "events": [{"ts": int(e["ts"] * 1000), "dir": e["dir"], "text": e["text"]} for e in events]})
    return {"generatedAt": int(now * 1000), "minutes": minutes, "nodes": out_nodes, "edges": out_edges}


def claude_open():
    """Claude Code sessions with a live process: {id: {cwd, name, status, startTs}},
    from the file each process keeps in sessions/. None if there's no such folder."""
    out, known = {}, False
    for root in claude_roots():
        folder = root.parent / "sessions"
        if not folder.is_dir():
            continue
        known = True
        for path in list(folder.glob("*.json"))[:500]:
            try:
                data = json.loads(path.read_text())
                pid = int(data["pid"])
                session = data["sessionId"]
                if pid <= 0 or not isinstance(session, str):
                    continue
                try:
                    os.kill(pid, 0)
                except PermissionError:
                    pass
                # The pid may have been reused since: compare when it started.
                stat = Path("/proc/%d/stat" % pid)
                if data.get("procStart") and stat.exists() and \
                        stat.read_text().rsplit(")", 1)[1].split()[19] != str(data["procStart"]):
                    continue
            except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError):
                continue
            started = data.get("startedAt")
            out["claude:" + session] = {
                "cwd": data["cwd"] if isinstance(data.get("cwd"), str) else "",
                "name": data["name"] if isinstance(data.get("name"), str) else "",
                "status": data.get("status"),
                "startTs": started / 1000 if isinstance(started, (int, float)) else None,
            }
    return out if known else None


def codex_open():
    """Codex threads with a live process: a running codex keeps its session log
    open. {id: log path}, or None where open files can't be listed."""
    paths = set()
    if Path("/proc/self/fd").is_dir():
        for proc in Path("/proc").iterdir():
            if not proc.name.isdigit():
                continue
            try:
                if not (proc / "comm").read_text().startswith("codex"):
                    continue
                for fd in (proc / "fd").iterdir():
                    try:
                        paths.add(os.readlink(str(fd)))
                    except OSError:
                        continue
            except OSError:
                continue
    else:
        lsof = next((x for x in ("/usr/sbin/lsof", "/usr/bin/lsof") if os.path.exists(x)), None)
        if lsof is None:
            return None
        try:
            found = subprocess.run([lsof, "-a", "-c", "codex", "-u", str(os.getuid()), "-Fn"],
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=4)
        except (OSError, subprocess.SubprocessError):
            return None
        paths = {line[1:] for line in found.stdout.decode("utf-8", "replace").splitlines() if line.startswith("n")}
    logs = [Path(p) for p in paths if p.endswith(".jsonl")]
    return {agent_id("codex", p): p for p in logs if inside(p, codex_roots())}


def mark_running(nodes):
    """Set `running` on each node: a session is running while its process lives,
    even when it's idle; subagents and runs, while they work. Open sessions
    too quiet to be in the window are added. Returns the agents whose open
    sessions could be told: for the others, `running` is only a guess."""
    now = time.time()
    claude, codex = claude_open(), codex_open()
    by_id = {n["id"]: n for n in nodes}
    for n in nodes:
        opened = claude if n["agent"] == "claude" else codex
        if n["kind"] == "run":
            n["running"] = not n["finished"] and now - n["lastTs"] / 1000 < 6 * 3600
            n["active"] = n["running"]
        elif n["kind"] == "subagent" or opened is None:
            n["running"] = n["active"]
        else:
            n["running"] = n["id"] in opened
            n["active"] = n["active"] and n["running"]
    for key, info in (claude or {}).items():
        n = by_id.get(key)
        if n is None:
            session = key[len("claude:"):]
            last = 0
            if re.match(r"[0-9a-zA-Z-]+\Z", session):
                for root in claude_roots():
                    for path in root.glob("*/" + session + ".jsonl"):
                        try:
                            last = max(last, path.stat().st_mtime)
                        except OSError:
                            pass
            n = quiet_node(key, "claude", info["cwd"], info["startTs"] or last or now, last)
            nodes.append(n)
        # Claude Code says itself whether it's working or waiting for you.
        if info["status"] in ("busy", "idle"):
            n["active"] = info["status"] == "busy"
        n["detail"] = n["detail"] or short(info["name"], 160)
    for key, path in (codex or {}).items():
        if key in by_id:
            continue
        meta = codex_meta(path)
        if meta.get("parent_thread_id") or isinstance(meta.get("source"), dict):
            continue        # a subagent's thread, not an instance
        try:
            last = path.stat().st_mtime
        except OSError:
            last = 0
        cwd = meta.get("cwd") if isinstance(meta.get("cwd"), str) else ""
        nodes.append(quiet_node(key, "codex", cwd, parse_time(meta.get("timestamp")) or last or now, last))
    return {agent for agent, opened in (("claude", claude), ("codex", codex)) if opened is not None}


def open_swarm(minutes):
    """The swarm without what's over: the sessions that are open now, however
    quiet, and the subagents, runs and sessions they started that are still
    going. One that ended stays only while something it started goes on.
    Sessions of an agent whose processes can't be listed all stay."""
    now = time.time()
    graph = swarm(minutes, MAX_AGENTS)
    known = mark_running(graph["nodes"])
    by_id = {n["id"]: n for n in graph["nodes"]}

    def is_open(n):
        return n["kind"] == "session" and (n["running"] or n["agent"] not in known)

    def going(n):
        quiet = now - n["lastTs"] / 1000
        if n["kind"] == "session":      # one started by another agent may not be listed as open
            return is_open(n) or bool(n["parent"]) and not n["finished"] and quiet < SWARM_ACTIVE
        return n["running"] or n["kind"] == "subagent" and not n["finished"] and quiet < SWARM_QUIET

    def chain(n):
        """The node, then the agent that started it, up to the first."""
        out = []
        while n and n not in out:
            out.append(n)
            n = by_id.get(n["parent"])
        return out

    wanted = set()
    for n in graph["nodes"]:
        line = chain(n)
        tops = [i for i, a in enumerate(line) if is_open(a)]
        if going(n) and tops:
            wanted.update(a["id"] for a in line[:tops[-1] + 1])
    # Open sessions come first, so subagents can't crowd one out.
    ranked = sorted((n for n in graph["nodes"] if n["id"] in wanted),
                    key=lambda n: (not is_open(n), -n["lastTs"]))
    nodes = ranked[:MAX_SWARM_NODES]
    keep = {n["id"] for n in nodes}
    for n in nodes:
        if n["parent"] not in keep:
            n["parent"] = ""
    graph["nodes"] = sorted(nodes, key=lambda n: -n["lastTs"])
    graph["edges"] = [e for e in graph["edges"] if e["from"] in keep and e["to"] in keep]
    return graph


def quiet_node(key, agent, cwd, first, last):
    folder = cwd.rstrip("/").split("/")[-1]
    home = str(Path.home())
    return {"id": short(key, 120), "agent": agent, "kind": "session",
            "label": short(folder or ("Claude Code" if agent == "claude" else "Codex"), 80), "detail": "", "model": "",
            "project": short("~" + cwd[len(home):] if cwd == home or cwd.startswith(home + "/") else cwd, 300),
            "parent": "", "firstTs": int(first * 1000), "lastTs": int(last * 1000),
            "calls": 0, "active": False, "finished": False, "running": True}


def main():
    args = sys.argv[1:]
    if "--swarm" in args:
        minutes = 60
        if "--minutes" in args[:-1]:
            try:
                minutes = max(1, min(int(args[args.index("--minutes") + 1]), 7 * 24 * 60))
            except ValueError:
                pass
        json.dump(open_swarm(minutes), sys.stdout)
        return
    if "--agents" in args:
        hours = 24
        if "--hours" in args[:-1]:
            try:
                hours = max(1, min(int(args[args.index("--hours") + 1]), 24 * 30))
            except ValueError:
                pass
        graph = swarm(hours * 60, MAX_AGENTS)
        # Per agent: how many messages it sent to or got from another agent.
        messages = {}
        for edge in graph["edges"]:
            for end in (edge["from"], edge["to"]):
                messages[end] = messages.get(end, 0) + len(edge["events"])
        mark_running(graph["nodes"])
        for n in graph["nodes"]:
            n["messages"] = messages.get(n["id"], 0)
        nodes = (governed_nodes(time.time() - hours * 3600) + graph["nodes"])[:MAX_AGENTS]
        json.dump({"generatedAt": graph["generatedAt"], "hours": hours, "agents": nodes}, sys.stdout)
        return
    if "--live" in args:
        only = args[args.index("--agent") + 1] if "--agent" in args[:-1] else None
        json.dump(live_calls(only=only[:200] if only else None), sys.stdout)
        return
    if "--event" in args:
        i = args.index("--event")
        json.dump(event_detail(args[i + 1] if i + 1 < len(args) else ""), sys.stdout)
        return
    hours = HOURS
    if "--hours" in args:
        i = args.index("--hours")
        hours = 168 if i + 1 < len(args) and args[i + 1] == "168" else HOURS
    now = time.time()
    window = Window(now, hours)
    per_agent, guarded, hits, builtin_hits = guard_summary(window)
    empty = {"block": 0, "ask": 0, "flag": 0, "hourly": [0] * window.buckets, "tools": {}}
    agents = []
    for agent_id, name, scan, permissions in (
        ("claude", "Claude Code", scan_claude, claude_permissions),
        ("codex", "Codex", scan_codex, codex_permissions),
    ):
        tally = Tally(agent_id, name, window)
        try:
            scan(tally)
        except Exception as error:  # one broken agent must not hide the other
            print(f"{agent_id}: {error}", file=sys.stderr)
        record = tally.record()
        guard = dict(per_agent.get(agent_id) or empty)
        # A flagged call is also in the session log, so it is part of the
        # counts already; clamp in case the two disagree at the window's edge.
        record["flaggedHourly"] = [min(f, n) for f, n in zip(guard.pop("hourly"), record["hourly"])]
        flagged_tools = guard.pop("tools")
        for tool in record["tools"]:
            tool["flagged"] = min(flagged_tools.get(tool["name"], 0), tool["count"])
        record["flagged"] = min(guard["block"] + guard["ask"] + guard["flag"], record["total"])
        record["guard"] = guard
        try:
            record["permissions"] = permissions()
        except Exception as error:
            print(f"{agent_id} permissions: {error}", file=sys.stderr)
            record["permissions"] = None
        agents.append(record)
    agents.sort(key=lambda a: -a["total"])
    json.dump({
        "generatedAt": int(now * 1000),
        "hours": window.hours,
        "bucketHours": window.bucket_hours,
        "total": sum(a["total"] for a in agents),
        "agents": agents,
        "guarded": guarded,
        "ruleHits": hits,
        "builtinHits": builtin_hits,
    }, sys.stdout)


if __name__ == "__main__":
    main()
