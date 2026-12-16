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
"""

import json
import os
import re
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


class Tally:
    def __init__(self, agent_id, name, now, since):
        self.id = agent_id
        self.name = name
        self.now = now
        self.since = since
        self.ids = set()
        self.tools = {}
        self.hourly = [0] * HOURS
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
        bucket = HOURS - 1 - int((self.now - stamp) // 3600)
        self.hourly[max(0, min(HOURS - 1, bucket))] += 1
        self.sessions.add(session)

    def record(self):
        tools = sorted(self.tools.items(), key=lambda kv: (-kv[1], kv[0]))
        return {
            "id": self.id,
            "name": self.name,
            "total": self.total,
            "sessions": len(self.sessions),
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


def short(value):
    return clean_name(str(value), "")[:MAX_TEXT] if value is not None else None


def tidy_path(path):
    home = str(Path.home())
    path = str(path)
    return short("~" + path[len(home):] if path == home or path.startswith(home + "/") else path)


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


def guard_events(now, since):
    """agent-guard's log of blocked, asked and flagged calls, per agent, with
    the same hourly buckets as the tool counts and a count per tool name so the
    bars can show the flagged share of each."""
    state = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "agent-guard"
    per_agent = {}
    for path in (state / "events.jsonl.1", state / "events.jsonl"):
        for event in lines(path, b'"outcome"') if path.exists() else []:
            if not isinstance(event, dict):
                continue
            ts = event.get("ts")
            if not isinstance(ts, (int, float)) or ts / 1000 < since:
                continue
            outcome = event.get("outcome")
            if outcome not in ("block", "ask", "flag"):
                continue
            agent = per_agent.setdefault(str(event.get("agent")), {
                "block": 0, "ask": 0, "flag": 0, "recent": [], "hourly": [0] * HOURS, "tools": {}})
            agent[outcome] += 1
            bucket = HOURS - 1 - int((now - ts / 1000) // 3600)
            agent["hourly"][max(0, min(HOURS - 1, bucket))] += 1
            tool = clean_name(event.get("tool"))
            agent["tools"][tool] = agent["tools"].get(tool, 0) + 1
            targets = event.get("targets") if isinstance(event.get("targets"), list) else []
            agent["recent"].append({
                "ts": int(ts),
                "tool": clean_name(event.get("tool")),
                "outcome": outcome,
                "target": tidy_path(targets[0]) if targets and isinstance(targets[0], str) else "",
                "rule": short((event.get("rules") or [""])[0]) if isinstance(event.get("rules"), list) else "",
            })
    for agent in per_agent.values():
        agent["recent"] = sorted(agent["recent"], key=lambda e: -e["ts"])[:20]
    return per_agent


def main():
    now = time.time()
    events = guard_events(now, now - HOURS * 3600)
    since = now - HOURS * 3600
    agents = []
    for agent_id, name, scan, permissions in (
        ("claude", "Claude Code", scan_claude, claude_permissions),
        ("codex", "Codex", scan_codex, codex_permissions),
    ):
        tally = Tally(agent_id, name, now, since)
        try:
            scan(tally)
        except Exception as error:  # one broken agent must not hide the other
            print(f"{agent_id}: {error}", file=sys.stderr)
        record = tally.record()
        guard = events.get(agent_id) or {"block": 0, "ask": 0, "flag": 0, "recent": [], "hourly": [0] * HOURS, "tools": {}}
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
        "hours": HOURS,
        "total": sum(a["total"] for a in agents),
        "agents": agents,
    }, sys.stdout)


if __name__ == "__main__":
    main()
