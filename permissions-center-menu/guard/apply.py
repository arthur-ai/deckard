#!/usr/bin/env python3
"""agent-guard control: everything the plugin window changes goes through here.

    apply.py status              JSON: policy, proposal, hooks, key, venv
    apply.py apply               proposed.json -> policy.json, install hook, sync agents
    apply.py on | off            register / unregister the hook (policy kept)
    apply.py discard             drop the pending proposal
    apply.py remove-rule <ids>   drop rules ("r1" or "r1,r3") from the live policy and re-sync
    apply.py proposal-set <ids> <block|ask|flag>
                                 change the action of proposed rules (ids "r1,r2")
    apply.py proposal-keep <n>   keep live rules the proposal would remove
                                 (indexes into its remove list, "0,2")
    apply.py set-key             one JSON line on stdin: {"key": "..."}; empty deletes
    apply.py setup               create the private venv with the Anthropic SDK
    apply.py govern <id>         install the hook in another agent too (agents.json says how)
    apply.py ungovern <id>       take it out again
    apply.py set-drafter <api|claude|codex>
                                 how translate.py drafts rules: the Anthropic API, or the
                                 Claude Code or Codex command line the person is signed in to

Agent config files are backed up before every change and only entries this
script added are ever removed (tracked in ~/.config/agent-guard/applied.json).
Prints one JSON object; exit 1 with {"error": ...} on failure.
"""

import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HOME = Path.home()
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config") / "agent-guard"
SHARE = Path(os.environ.get("XDG_DATA_HOME") or HOME / ".local/share") / "agent-guard"
STATE = Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local/state") / "agent-guard"
POLICY = CONFIG / "policy.json"
PROPOSED = CONFIG / "proposed.json"
APPLIED = CONFIG / "applied.json"
KEY_FILE = CONFIG / "api-key"
SETTINGS = CONFIG / "settings.json"
DRAFTERS = ("api", "claude", "codex")
# GUI sessions often start with a short PATH; translate.py looks in the same places.
CLI_DIRS = [HOME / ".local/bin", HOME / ".local/state/omarchy/agent-accounts/bin", HOME / ".claude/local",
            HOME / ".npm-global/bin", HOME / ".bun/bin", Path("/opt/homebrew/bin"), Path("/usr/local/bin"), Path("/usr/bin")]
VENV = SHARE / "venv"
HOOK_SRC = Path(__file__).resolve().parent / "hook.py"
HOOK_DST = SHARE / "hook.py"
AGENTS_SRC = HOOK_SRC.parent / "agents.json"      # read by the hook, so installed beside it
ICON_SRC = HOOK_SRC.parent.parent / "owl.svg"
ICON_DST = SHARE.parent / "icons/hicolor/scalable/apps/agent-guard-symbolic.svg"
CLAUDE_SETTINGS = Path(os.environ.get("CLAUDE_CONFIG_DIR") or HOME / ".claude") / "settings.json"
CODEX_HOOKS = Path(os.environ.get("CODEX_HOME") or HOME / ".codex") / "hooks.json"
GOVERNED = CONFIG / "governed.json"                  # {"agents": [other agents the person chose], "released": [of BASE, ones they let go]}
BASE = ("claude", "codex")                              # governed unless the person lets them go
MAC = sys.platform == "darwin"
MARK = "agent-guard/hook.py"
FILE_MARK = "deckard agent-guard"                    # in every file that is wholly ours


def out(payload, code=0):
    print(json.dumps(payload))
    sys.exit(code)


def fail(message):
    out({"error": message}, 1)


def read_json(path, default):
    if not path.exists():
        return default
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def write_json(path, payload, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix="." + path.name + ".")
    with os.fdopen(fd, "w") as handle:
        json.dump(payload, handle, indent=2)
        handle.write("\n")
    os.chmod(tmp, mode)
    os.replace(tmp, path)


def backup(path):
    if path.exists():
        shutil.copy2(path, path.with_name(path.name + f".bak.agent-guard.{int(time.time())}"))
        # Keep the five newest backups per file.
        olds = sorted(path.parent.glob(path.name + ".bak.agent-guard.*"))
        for old in olds[:-5]:
            old.unlink(missing_ok=True)


def hook_command(agent):
    # On macOS an agent started from the Dock gets a bare PATH whose python3
    # may be a stub that asks to install developer tools, so the hook names the
    # interpreter that ran this script. Linux keeps python3 from PATH.
    python = shlex.quote(sys.executable) if sys.platform == "darwin" and sys.executable else "python3"
    return f"{python} -I {shlex.quote(str(HOOK_DST))} --agent {agent}"


# ------------------------------------------------------------------ agents

def strip_hook(hooks_root):
    """Remove our PreToolUse entries; return True if anything changed."""
    groups = hooks_root.get("PreToolUse")
    if not isinstance(groups, list):
        return False
    changed = False
    kept = []
    for group in groups:
        inner = group.get("hooks") if isinstance(group, dict) else None
        if isinstance(inner, list):
            mine = [h for h in inner if isinstance(h, dict) and MARK in str(h.get("command", ""))]
            if mine:
                changed = True
                inner = [h for h in inner if h not in mine]
                if not inner:
                    continue
                group = dict(group, hooks=inner)
        kept.append(group)
    if kept:
        hooks_root["PreToolUse"] = kept
    else:
        hooks_root.pop("PreToolUse", None)
    return changed


def claude_rule_strings(rules):
    """agent-guard rules as Claude Code permission rules: the first layer."""
    def path_form(pattern):
        return "/" + pattern if pattern.startswith("/") else pattern   # "//abs" = absolute
    deny, ask = [], []
    for rule in rules:
        if rule["action"] == "flag":
            continue
        target = deny if rule["action"] == "block" else ask
        p = path_form(rule["pattern"])
        # A plain path may be a folder: cover what's inside it too.
        forms = [p] if any(ch in p for ch in "*?[") else [p.rstrip("/"), p.rstrip("/") + "/**"]
        for form in forms:
            if rule["access"] == "any":
                target.append(f"Read({form})")
            target.append(f"Edit({form})")
    return deny, ask


def sync_claude(rules, enabled, applied):
    settings = read_json(CLAUDE_SETTINGS, {})
    if settings is None:
        raise RuntimeError(f"{CLAUDE_SETTINGS} isn't valid JSON; fix it first")
    before = json.dumps(settings, sort_keys=True)

    hooks = settings.setdefault("hooks", {})
    strip_hook(hooks)
    perms = settings.setdefault("permissions", {})
    for kind in ("deny", "ask"):
        ours = set(applied.get("claude_" + kind, []))
        current = perms.get(kind, [])
        perms[kind] = [r for r in current if r not in ours]

    added = {"deny": [], "ask": []}
    if enabled:
        hooks.setdefault("PreToolUse", []).append(
            # Not "*": Devin runs these hooks too and reads the matcher as a regular expression.
            {"matcher": "", "hooks": [{"type": "command", "command": hook_command("claude"), "timeout": 10}]})
        deny, ask = claude_rule_strings(rules)
        for kind, new in (("deny", deny), ("ask", ask)):
            for rule in new:
                if rule not in perms[kind]:
                    perms[kind].append(rule)
                    added[kind].append(rule)

    for kind in ("deny", "ask"):
        if not perms.get(kind):
            perms.pop(kind, None)
    if not perms:
        settings.pop("permissions", None)
    if not hooks:
        settings.pop("hooks", None)

    if json.dumps(settings, sort_keys=True) != before:
        backup(CLAUDE_SETTINGS)
        write_json(CLAUDE_SETTINGS, settings, mode=CLAUDE_SETTINGS.stat().st_mode & 0o777 if CLAUDE_SETTINGS.exists() else 0o644)
    applied["claude_deny"] = added["deny"]
    applied["claude_ask"] = added["ask"]


def sync_codex(enabled):
    if not CODEX_HOOKS.parent.exists():
        return
    data = read_json(CODEX_HOOKS, {})
    if data is None:
        raise RuntimeError(f"{CODEX_HOOKS} isn't valid JSON; fix it first")
    before = json.dumps(data, sort_keys=True)
    hooks = data.setdefault("hooks", {})
    strip_hook(hooks)
    if enabled:
        hooks.setdefault("PreToolUse", []).append(
            {"hooks": [{"type": "command", "command": hook_command("codex"), "timeout": 10}]})
    if json.dumps(data, sort_keys=True) != before:
        backup(CODEX_HOOKS)
        write_json(CODEX_HOOKS, data, mode=CODEX_HOOKS.stat().st_mode & 0o777 if CODEX_HOOKS.exists() else 0o644)


def hook_registered(path):
    data = read_json(path, {})
    if not isinstance(data, dict):
        return False
    for group in (data.get("hooks") or {}).get("PreToolUse", []) or []:
        for h in (group or {}).get("hooks", []) or []:
            if isinstance(h, dict) and MARK in str(h.get("command", "")):
                return True
    return False


# ------------------------------------------------------------------ other agents
#
# agents.json describes each one. Its "install" says where the hook goes:
#   json   an entry for a list inside a settings file the person may also use
#   block  lines added at the end of such a file (TOML, YAML or Lua), between two marker lines
#   files  whole files of ours: plugins, or small scripts that start the hook
# "through" means the agent runs Claude Code's hooks itself: nothing to install.

def agent_specs():
    return json.loads(AGENTS_SRC.read_text())["agents"]


def governed():
    data = read_json(GOVERNED, {})
    ids = data.get("agents") if isinstance(data, dict) else None
    return [i for i in ids if isinstance(i, str)] if isinstance(ids, list) else []


def released():
    data = read_json(GOVERNED, {})
    ids = data.get("released") if isinstance(data, dict) else None
    return [i for i in BASE if i in ids] if isinstance(ids, list) else []


def base_present(ident):
    return ident == "claude" or CODEX_HOOKS.parent.exists()


def base_registered(ident):
    return hook_registered(CLAUDE_SETTINGS if ident == "claude" else CODEX_HOOKS)


def sync_base(ident, rules, on, applied):
    if ident == "claude":
        sync_claude(rules, on, applied)
    else:
        sync_codex(on)


def codex_trusted():
    """Codex skips a hook until the person trusts it, and notes that in
    config.toml by the hook's place in hooks.json. Only that there is a note
    can be checked, not that it is for the hook as it is now."""
    try:
        config = (CODEX_HOOKS.parent / "config.toml").read_text(errors="replace")
    except OSError:
        return False
    groups = ((read_json(CODEX_HOOKS, {}) or {}).get("hooks") or {}).get("PreToolUse") or []
    return any(f"hooks.json:pre_tool_use:{i}:{j}\"" in config for i, group in enumerate(groups)
               for j, hook in enumerate((group or {}).get("hooks") or []) if MARK in str((hook or {}).get("command", "")))


def agent_path(install, path):
    """A path from agents.json here: ~ expanded, and moved if the agent's own
    variable for its folder is set."""
    if isinstance(path, dict):
        path = path["darwin" if MAC else "linux"]
    for variable, default in (install.get("env") or {}).items():
        moved = os.environ.get(variable)
        if moved and (path == default or path.startswith(default + "/")):
            return Path(moved + path[len(default):])
    return Path(HOME, path[2:]) if path.startswith("~/") else Path(path)


def python():
    """The Python that runs the hook for other agents: a full path, since some
    clear the environment first."""
    if MAC and sys.executable:
        return sys.executable
    return "/usr/bin/python3" if os.path.exists("/usr/bin/python3") else "python3"


def with_command(value, command):
    if isinstance(value, dict):
        return {k: with_command(v, command) for k, v in value.items()}
    if isinstance(value, list):
        return [with_command(v, command) for v in value]
    return value.replace("COMMAND", command) if isinstance(value, str) else value


def is_ours(entry):
    text = json.dumps(entry)
    return MARK in text or "deckard-agent-guard" in text


def is_our_file(path):
    text = path.read_text(errors="replace")
    return FILE_MARK in text or '"deckard-guard"' in text       # the second: a manifest with no room for comments


def write_text(path, text, mode):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix="." + path.name + ".")
    with os.fdopen(fd, "w") as handle:
        handle.write(text)
    os.chmod(tmp, mode)
    os.replace(tmp, path)


def real(path):
    """Settings files are often links into a dotfiles folder: change the file, keep the link."""
    return Path(os.path.realpath(path))


def json_spec(install):
    """Where the entry goes. Some agents read one of two files: the second one
    only while the first has hooks of its own in it."""
    spec = install["json"]
    other = spec.get("unless")
    if other:
        node = read_json(agent_path(install, other["file"]), {})
        if node is None:
            raise RuntimeError(f"{agent_path(install, other['file'])} isn't plain JSON, so Deckard can't tell where its hook goes")
        if isinstance(node, dict) and node.get(other["list"][0]):
            return {**spec, **other}
    return spec


def sync_json(install, command, enabled, created):
    if not enabled and install["json"].get("unless"):
        for spec in (install["json"], {**install["json"], **install["json"]["unless"]}):
            sync_json_at(install, spec, command, False, created)
        return
    sync_json_at(install, json_spec(install), command, enabled, created)


def prune(folder):
    """Remove the folders of ours that are now empty."""
    while "deckard" in str(folder.name) or "deckard" in str(folder.parent.name):
        if any(folder.iterdir()):
            return
        folder.rmdir()
        folder = folder.parent


def sync_json_at(install, spec, command, enabled, created):
    path = real(agent_path(install, spec["file"]))
    data = read_json(path, {})
    if not isinstance(data, dict):
        raise RuntimeError(f"{path} isn't plain JSON (it may have comments), so Deckard can't add its hook to it")
    before, before_top = json.dumps(data, sort_keys=True), dict(data)
    parents, node = [], data
    for key in spec["list"][:-1]:
        parents.append((node, key))
        node = node.setdefault(key, {})
        if not isinstance(node, dict):
            raise RuntimeError(f"{path} has something else where hooks go")
    last = spec["list"][-1]
    current = node.get(last, [])
    if not isinstance(current, list):
        raise RuntimeError(f"{path} has something else where hooks go")
    kept = [e for e in current if not is_ours(e)]
    if not enabled and len(kept) == len(current):
        return
    if enabled:
        if before_top and any(before_top.get(key) is not True for key in spec.get("on", [])):
            raise RuntimeError(f"Hooks are turned off in {path}. Turn them on there first")
        for key, value in (spec.get("top") or {}).items():
            data.setdefault(key, value)
        # Some take only the path of a script, not a command line.
        script = next((str(agent_path(install, f)) for f in install.get("files", {}) if f.endswith(".sh")), "")
        kept.append(with_command(spec["entry"], script if spec.get("script") else command))
    if kept:
        node[last] = kept
    else:
        node.pop(last, None)
        for parent, key in reversed(parents):
            if not parent[key]:
                parent.pop(key)
    if json.dumps(data, sort_keys=True) == before:
        return
    if not enabled and str(path) in created and all((spec.get("top") or {}).get(k) == v for k, v in data.items()):
        path.unlink()                  # we made it, and nothing else is in it
        created.remove(str(path))
        prune(path.parent)
        return
    if not path.exists():
        created.append(str(path))
    backup(path)
    write_json(path, data, mode=path.stat().st_mode & 0o777 if path.exists() else 0o600)


OUR_BLOCK = re.compile(r"\n*(?:#|--) >>> " + FILE_MARK + r".*?(?:#|--) <<< " + FILE_MARK + r"[^\n]*\n?", re.S)


def fits(kind, kept):
    """Whether lines can go at the end of this YAML or Lua file: there is no
    parser for either here, so anything out of the ordinary is left alone."""
    lines = [line for line in kept.splitlines() if line.strip()]
    if kind == "yaml":                 # a list whose items start at the margin
        return all(line.startswith(("- ", " ", "#")) for line in lines) and \
            not next((line for line in lines if not line.startswith("#")), "- ").startswith(" ")
    return not any(line.startswith("return") for line in lines)      # Lua: nothing may follow it


def sync_block(install, command, enabled, created):
    spec = install["block"]
    kind, comment = spec["file"].rsplit(".", 1)[-1], "--" if spec["file"].endswith(".lua") else "#"
    path = real(agent_path(install, spec["file"]))
    text = path.read_text() if path.exists() else ""
    kept = OUR_BLOCK.sub("\n", text)
    if kept.strip() == "" or kind == "yml" and kept.strip() == "[]":
        kept = ""
    new = kept
    if enabled:
        # A table can appear only once: with one there already, leave its header out.
        body = spec["text"]
        if spec.get("table") and re.search(r"^\s*\[" + re.escape(spec["table"]) + r"\]", kept, re.M):
            body = spec["inTable"]
        plugin = next((str(agent_path(install, f)) for f in install.get("files", {}) if f.endswith(".mjs")), "")
        body = body.replace('"COMMAND"', json.dumps(command)).replace('"__PLUGIN__"', json.dumps(plugin))
        if kind != "toml" and not fits("yaml" if kind == "yml" else kind, kept):
            raise RuntimeError(f"Deckard's hook doesn't fit into {path} as it is now, so nothing was changed")
        new = (kept.rstrip("\n") + "\n\n" if kept else "") + \
            f"{comment} >>> {FILE_MARK} (installed by Deckard; remove it from Deckard's Agents page)\n{body.strip()}\n{comment} <<< {FILE_MARK}\n"
        try:
            import tomllib             # Python 3.11 and later: a broken file could stop the agent
            node = tomllib.loads(new) if kind == "toml" else {}
            for key in spec.get("on", []):
                node = node.get(key, {})
            if spec.get("on") and node is not True:
                raise RuntimeError(f"Hooks are turned off in {path}. Turn them on there first")
        except ImportError:
            pass
        except ValueError:
            raise RuntimeError(f"Deckard's hook doesn't fit into {path} as it is now, so nothing was changed")
    if new == text:
        return
    if not new and kind == "yml" and str(path) not in created:
        new = "[]\n"                   # an empty file isn't a list
    if not new and str(path) in created:
        path.unlink()
        created.remove(str(path))
        return
    if not path.exists():
        created.append(str(path))
    backup(path)
    write_text(path, new, path.stat().st_mode & 0o777 if path.exists() else 0o600)


def sync_files(install, command, enabled):
    plugin = next((str(agent_path(install, f)) for f in install["files"] if f.endswith(".py")), "")
    for target, source in install["files"].items():
        path = agent_path(install, target)
        ours = path.is_file() and is_our_file(path)
        if path.exists() and not ours:
            raise RuntimeError(f"{path} already exists and isn't Deckard's")
        if not enabled:
            if ours:
                path.unlink()
                prune(path.parent)
            continue
        text = (HOOK_SRC.parent / "plugins" / source).read_text()
        for token, value in (("__PYTHON__", python()), ("__HOOK__", str(HOOK_DST)), ("__PLUGIN__", plugin)):
            text = text.replace(token, json.dumps(value)[1:-1])
        text = text.replace("COMMAND", command) if path.suffix in (".sh", "") else text
        if not ours or path.read_text() != text:
            write_text(path, text, 0o700 if text.startswith("#!") else 0o600)


def sync_agent(ident, spec, enabled, applied):
    install = spec.get("install") or {}
    command = f"{shlex.quote(python())} -I {shlex.quote(str(HOOK_DST))} --agent {ident}"
    renamed = [agent_path(install, path) for path in install.get("renamed", [])]     # new folder, old folder
    if enabled and renamed and renamed[1].exists() and not renamed[0].exists():
        raise RuntimeError(f"{spec['name']} would stop reading {renamed[1]} once {renamed[0]} exists. Move that folder there first")
    if enabled and install.get("needs") and not agent_path(install, install["needs"]).exists():
        raise RuntimeError(f"{spec['name']} hasn't been set up here yet. Start it once, then try again")
    created = applied.setdefault("created", [])
    # Files first when adding (the settings point at them), last when removing.
    steps = [("files", lambda: sync_files(install, command, enabled)),
             ("json", lambda: sync_json(install, command, enabled, created)),
             ("block", lambda: sync_block(install, command, enabled, created))]
    for kind, step in steps if enabled else reversed(steps):
        if kind in install:
            step()


def installed(spec, ident):
    """Whether the hook is where it should be now."""
    install = spec.get("install") or {}
    try:
        for target in install.get("files", {}):
            if not is_our_file(agent_path(install, target)):
                return False
        if "json" in install:
            where = json_spec(install)
            node = read_json(agent_path(install, where["file"]), {})
            for key in where["list"]:
                node = node.get(key) if isinstance(node, dict) else None
            if not isinstance(node, list) or not any(is_ours(e) for e in node):
                return False
        if "block" in install and not OUR_BLOCK.search(agent_path(install, install["block"]["file"]).read_text()):
            return False
    except (OSError, RuntimeError):
        return False
    return bool(install)


def finished(spec):
    """Whether the person has done a step only they can, where that can be seen."""
    check = (spec.get("install") or {}).get("finished")
    try:
        return not check or check["text"] in agent_path(spec["install"], check["file"]).read_text(errors="replace")
    except OSError:
        return False


def hook_paths(ids):
    """The files of other agents that hold our hook: hook.py asks before one is changed."""
    specs, paths = agent_specs(), set()
    for ident in ids:
        install = (specs.get(ident) or {}).get("install") or {}
        shared = [install[k] for k in ("json", "block", "finished") if k in install]
        shared += [spec["unless"] for spec in shared if spec.get("unless")]
        for path in [spec["file"] for spec in shared] + list(install.get("files", {})):
            paths |= {str(agent_path(install, path)), str(real(agent_path(install, path)))}
    return sorted(paths)


def write_governed(ids, let_go):
    write_json(GOVERNED, {"agents": sorted(ids), "released": sorted(let_go), "paths": hook_paths(ids)})


def agent_states(enabled):
    """What the Agents page says about each agent the guard can be in:
    off | on | waiting (chosen, but the guard is off) | unfinished (the person
    has a step left) | broken (chosen, but the hook is gone) | through (it runs Claude Code's or Codex's hooks)."""
    chosen, let_go = governed(), released()
    out = {}
    for ident, spec in agent_specs().items():
        base = spec.get("through")
        if ident in BASE:
            if not base_present(ident):
                continue
            state = "off" if ident in let_go else "waiting" if not enabled else "broken" if not base_registered(ident) \
                else "unfinished" if ident == "codex" and not codex_trusted() else "on"
        elif base:
            state = "through" if base_registered(base) else "waiting" if not enabled and base not in let_go else "off"
        elif ident not in chosen:
            state = "off"
        else:
            state = "waiting" if not enabled else "broken" if not installed(spec, ident) else "on" if finished(spec) else "unfinished"
        out[ident] = {"name": spec["name"], "state": state, "canAsk": bool(spec.get("ask")),
                      "through": spec.get("through") or "",
                      "partly": bool(spec.get("partly")), "step": spec.get("step") or "", "note": spec.get("note") or ""}
    return out


def set_base(ident, on):
    """Govern Claude Code or Codex, or let it go. Its rules and hook leave its
    settings; the policy stays for the other agents."""
    if on and not base_present(ident):
        fail("Codex isn't installed.")
    policy = read_json(POLICY, None)
    policy = policy if isinstance(policy, dict) else {"enabled": False}
    enabled = policy.get("enabled", True)
    applied = read_json(APPLIED, {}) or {}
    if on and enabled:
        install_hook()
    sync_base(ident, policy.get("rules", []), on and enabled, applied)
    write_json(APPLIED, applied)
    write_governed(governed(), [i for i in released() if i != ident] + ([] if on else [ident]))
    out({"ok": True})


def set_governed(ident, on):
    if ident in BASE:
        return set_base(ident, on)
    spec = agent_specs().get(ident)
    if not spec or not spec.get("install"):
        fail("Deckard can't govern this agent yet.")
    policy = read_json(POLICY, None)
    enabled = isinstance(policy, dict) and policy.get("enabled", True)
    applied = read_json(APPLIED, {}) or {}
    ids = [i for i in governed() if i != ident]
    if on and enabled:
        install_hook()
    if enabled or not on:
        try:
            sync_agent(ident, spec, on, applied)
        except (OSError, RuntimeError) as error:
            if on:                     # don't leave half of it behind
                try:
                    sync_agent(ident, spec, False, applied)
                except (OSError, RuntimeError):
                    pass
                write_json(APPLIED, applied)
            fail(str(error).replace(str(HOME), "~") + ".")
        write_json(APPLIED, applied)
    write_governed(ids + [ident] if on else ids, released())
    out({"ok": True})


def install_icon():
    """The owl as a symbolic theme icon, named in the hook's notifications. The
    Omarchy shell tints -symbolic icons with the theme's text colour. Linux
    only: macOS notifications sent with osascript can't carry an icon."""
    if sys.platform == "darwin" or not ICON_SRC.exists():
        return
    ICON_DST.parent.mkdir(parents=True, exist_ok=True)
    if not ICON_DST.exists() or ICON_DST.read_bytes() != ICON_SRC.read_bytes():
        shutil.copyfile(ICON_SRC, ICON_DST)


def sync(enabled):
    policy = read_json(POLICY, None)
    rules = policy.get("rules", []) if isinstance(policy, dict) else []
    applied = read_json(APPLIED, {}) or {}
    if enabled:
        install_hook()
    let_go = released()
    for ident in BASE:
        sync_base(ident, rules, enabled and ident not in let_go, applied)
    # One agent's settings that can't be changed don't keep the guard out of the rest.
    problems, specs = [], agent_specs()
    for ident in governed():
        if ident in specs:
            try:
                sync_agent(ident, specs[ident], enabled, applied)
            except (OSError, RuntimeError) as error:
                problems.append(f"{specs[ident]['name']}: {error}")
    write_json(APPLIED, applied)
    if problems:
        raise RuntimeError(" ".join(problems))


def install_hook():
    SHARE.mkdir(parents=True, exist_ok=True)
    # The data first: the hook blocks every call when it can't read it.
    shutil.copy2(AGENTS_SRC, SHARE / AGENTS_SRC.name)
    shutil.copy2(HOOK_SRC, HOOK_DST)
    os.chmod(HOOK_DST, 0o700)
    # The hook protects its own source from agents: tell it where that is.
    (SHARE / "source").write_text(str(HOOK_SRC.parent) + "\n")
    install_icon()


# ------------------------------------------------------------------ commands

def find_cli(name):
    path = os.environ.get("PATH", "") + os.pathsep + os.pathsep.join(str(d) for d in CLI_DIRS)
    return shutil.which(name, path=path)


def drafters():
    """Which ways of drafting rules can work here."""
    return {"api": (VENV / "bin/python").exists(), "claude": bool(find_cli("claude")), "codex": bool(find_cli("codex"))}


def drafter(available):
    """The chosen drafter; with no choice saved, Claude Code if it's installed,
    then the API for anyone already set up for it, then Codex."""
    settings = read_json(SETTINGS, {})
    chosen = settings.get("drafter") if isinstance(settings, dict) else None
    if chosen in DRAFTERS:
        return chosen
    if available["claude"]:
        return "claude"
    if KEY_FILE.exists() or available["api"]:
        return "api"
    return "codex" if available["codex"] else "api"


def set_drafter(name):
    if name not in DRAFTERS:
        fail("Unknown way to draft rules.")
    settings = read_json(SETTINGS, {})
    settings = settings if isinstance(settings, dict) else {}
    settings["drafter"] = name
    write_json(SETTINGS, settings)
    out({"ok": True, "drafter": name})


def guard_works():
    """Whether the hook is in at least one agent it should be in. With none
    left to govern there is nothing to miss."""
    specs = agent_specs()
    base = [i for i in BASE if base_present(i) and i not in released()]
    others = [i for i in governed() if i in specs]
    return any(base_registered(i) for i in base) or any(installed(specs[i], i) for i in others) or not (base or others)


def status():
    policy = read_json(POLICY, None)
    proposed = read_json(PROPOSED, None)
    available = drafters()
    enabled = bool(isinstance(policy, dict) and policy.get("enabled", True) and guard_works())
    out({
        "enabled": enabled,
        "agents": agent_states(enabled),
        "policy": policy if isinstance(policy, dict) else None,
        "proposed": proposed if isinstance(proposed, dict) else None,
        "hooks": {"claude": hook_registered(CLAUDE_SETTINGS), "codex": hook_registered(CODEX_HOOKS)},
        "codexInstalled": CODEX_HOOKS.parent.exists(),
        "hasKey": KEY_FILE.exists(),
        "venvReady": (VENV / "bin/python").exists(),
        "drafter": drafter(available),
        "drafters": available,
        "policies": policy_states(policy if isinstance(policy, dict) else None,
                                  proposed if isinstance(proposed, dict) else None),
    })


# ------------------------------------------------------------------ pre-made policies
#
# Sets of rules added with one click on the Govern page. Clicking stages them
# in the review card like a drafted change, so nothing applies until Apply.
# Rules in a policy share a name, so the review card shows them as one row.

def _rules(name, reason, action, patterns, access="any"):
    return [{"pattern": p, "access": access, "action": action, "name": name, "reason": reason} for p in patterns]


POLICIES = [
    {"id": "media", "title": "Don't access my media",
     "description": "Keep agents out of your pictures, videos and music.",
     "rules": _rules("Media folders", "Your pictures, videos and music", "block",
                     ["~/Pictures", "~/Movies", "~/Music"] if MAC else ["~/Pictures", "~/Videos", "~/Music"])},
    {"id": "secrets", "title": "Protect keys and secrets",
     "description": "Block SSH, GPG and cloud credentials; ask before reading .env files.",
     "rules": _rules("Keys and credentials", "SSH, GPG and cloud credentials", "block",
                     ["~/.ssh", "~/.gnupg", "~/.aws", "~/.azure", "~/.config/gcloud", "~/.kube",
                      "~/.docker/config.json", "~/.netrc", "~/.pgpass", "~/.npmrc", "~/.pypirc"])
              + _rules(".env files", "Project secrets in .env files", "ask", ["**/.env", "**/.env.*"])},
    {"id": "documents", "title": "Stay out of my documents",
     "description": "Keep agents out of your Documents and Desktop folders.",
     "rules": _rules("Documents and Desktop", "Your personal documents", "block", ["~/Documents", "~/Desktop"])},
    {"id": "downloads", "title": "Stay out of my downloads",
     "description": "Keep agents out of your Downloads folder.",
     "rules": _rules("Downloads folder", "Your downloaded files", "block", ["~/Downloads"])},
    {"id": "browsers", "title": "Protect browser data",
     "description": "Block browser profiles: cookies, saved logins and history.",
     "rules": _rules("Browser profiles", "Cookies, saved logins and history", "block",
                     ["~/Library/Application Support/Google/Chrome", "~/Library/Application Support/Firefox",
                      "~/Library/Safari", "~/Library/Application Support/BraveSoftware",
                      "~/Library/Application Support/Arc", "~/Library/Cookies"] if MAC else
                     ["~/.mozilla", "~/.config/google-chrome", "~/.config/chromium", "~/.config/BraveSoftware",
                      "~/.config/vivaldi", "~/.config/microsoft-edge", "~/.zen"])},
    {"id": "passwords", "title": "Protect passwords",
     "description": "Block password stores and keychains.",
     "rules": _rules("Password stores", "Passwords and keychains", "block",
                     ["~/Library/Keychains", "~/Library/Application Support/1Password",
                      "~/Library/Application Support/Bitwarden"] if MAC else
                     ["~/.password-store", "~/.local/share/keyrings", "~/.config/Bitwarden", "~/.config/1Password",
                      "~/.local/share/KeePassXC"])},
    {"id": "messages", "title": "Keep out of my chats and mail",
     "description": "Block messaging apps' and mail clients' data.",
     "rules": _rules("Chats and mail", "Messages and mail", "block",
                     ["~/Library/Messages", "~/Library/Mail", "~/Library/Application Support/Signal",
                      "~/Library/Application Support/Slack", "~/Library/Application Support/discord",
                      "~/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram"] if MAC else
                     ["~/.config/Signal", "~/.config/Slack", "~/.config/discord", "~/.local/share/TelegramDesktop",
                      "~/.thunderbird", "~/.local/share/evolution"])},
    {"id": "shell", "title": "Ask before changing my setup",
     "description": "Ask before agents edit shell startup files, git config or system files.",
     "rules": _rules("Shell and system config", "Shell startup files, git config and system files", "ask",
                     ["~/.bashrc", "~/.bash_profile", "~/.zshrc", "~/.zprofile", "~/.profile", "~/.config/fish",
                      "~/.gitconfig", "/etc"], access="write")},
]


def policy_states(policy, proposed):
    """Each policy and how much of it is in force: none, partial, added, or
    staged (some of it waits in the review card)."""
    live = {r.get("pattern") for r in (policy or {}).get("rules", []) if isinstance(r, dict)}
    staged = {r.get("pattern") for r in (proposed or {}).get("rules", []) if isinstance(r, dict)}
    out = []
    for p in POLICIES:
        patterns = [r["pattern"] for r in p["rules"]]
        have = sum(1 for x in patterns if x in live)
        state = "staged" if any(x in staged for x in patterns) else \
            "added" if have == len(patterns) else "partial" if have else "none"
        out.append({"id": p["id"], "title": p["title"], "description": p["description"], "state": state,
                    "rules": [{k: r[k] for k in ("pattern", "access", "action", "name")} for r in p["rules"]]})
    return out


def find_policy(policy_id):
    for p in POLICIES:
        if p["id"] == policy_id:
            return p
    fail("Unknown policy.")


def stage_policy(policy_id):
    """Put a policy's rules in the review card, alongside any drafted change."""
    p = find_policy(policy_id)
    proposed = read_json(PROPOSED, None)
    if not isinstance(proposed, dict):
        proposed = {"version": 1, "description": "", "summary": "", "rules": [], "remove": [], "notes": [],
                    "model": "Pre-made policy", "createdAt": int(time.time() * 1000)}
    patterns = {r["pattern"] for r in p["rules"]}
    rules = [r for r in proposed.get("rules", []) if isinstance(r, dict) and r.get("pattern") not in patterns]
    rules += [dict(r) for r in p["rules"]]
    for i, rule in enumerate(rules, 1):
        rule["id"] = f"r{i}"
    proposed["rules"] = rules
    # A removal of one of these patterns no longer makes sense.
    proposed["remove"] = [r for r in proposed.get("remove", []) if isinstance(r, dict) and r.get("pattern") not in patterns]
    line = "Pre-made policy: " + p["title"]
    lines = [d for d in (proposed.get("description") or "").split("\n") if d]
    if line not in lines:
        proposed["description"] = "\n".join(lines + [line])
        proposed["summary"] = (proposed["summary"] + " " if proposed.get("summary") else "") + p["description"]
    write_json(PROPOSED, proposed)
    out({"ok": True})


def remove_policy(policy_id):
    """Take a policy's rules out of force, whatever their action now."""
    p = find_policy(policy_id)
    policy = read_json(POLICY, None)
    if not isinstance(policy, dict):
        fail("There's no policy.")
    patterns = {r["pattern"] for r in p["rules"]}
    policy["rules"] = [r for r in policy.get("rules", []) if r.get("pattern") not in patterns]
    for i, rule in enumerate(policy["rules"], 1):
        rule["id"] = f"r{i}"
    write_json(POLICY, policy)
    sync(policy.get("enabled", True))
    out({"ok": True})


def merge(policy, proposed):
    """Add the proposal's rules to the live policy. A proposed rule for a
    pattern that already has one replaces it, so a description can also
    change an existing rule ("let agents read ~/Downloads"), and the patterns
    in its remove list are taken away."""
    old = [r for r in (policy or {}).get("rules", []) if isinstance(r, dict) and r.get("pattern")]
    new = [r for r in proposed.get("rules", []) if isinstance(r, dict) and r.get("pattern")]
    patterns = {r["pattern"] for r in new} | {r.get("pattern") for r in proposed.get("remove", []) if isinstance(r, dict)}
    rules = [dict(r) for r in old if r["pattern"] not in patterns] + [dict(r) for r in new]
    for i, rule in enumerate(rules, 1):
        rule["id"] = f"r{i}"
    descriptions = [d for d in ((policy or {}).get("descriptions") or
                                [(policy or {}).get("description")]) if d] + [proposed.get("description") or ""]
    merged = dict(proposed, rules=rules, descriptions=[d for d in descriptions if d][-50:])
    merged.pop("description", None)
    merged.pop("remove", None)
    merged["enabled"] = True
    merged["appliedAt"] = int(time.time() * 1000)
    return merged


def apply():
    proposed = read_json(PROPOSED, None)
    if not isinstance(proposed, dict) or not (proposed.get("rules") or proposed.get("remove")):
        fail("There's no proposal to apply.")
    policy = read_json(POLICY, None)
    write_json(POLICY, merge(policy if isinstance(policy, dict) else None, proposed))
    PROPOSED.unlink(missing_ok=True)
    sync(True)
    out({"ok": True})


def set_enabled(enabled):
    policy = read_json(POLICY, None)
    if not isinstance(policy, dict):
        fail("There's no policy yet. Describe what to protect first.")
    policy["enabled"] = enabled
    write_json(POLICY, policy)
    sync(enabled)
    out({"ok": True})


def remove_rule(rule_id):
    # One id, or several ("r1,r3") for a rule shown as one row with many paths.
    if not re.fullmatch(r"r\d{1,4}(,r\d{1,4})*", rule_id or ""):
        fail("Unknown rule.")
    policy = read_json(POLICY, None)
    if not isinstance(policy, dict):
        fail("There's no policy.")
    drop = set(rule_id.split(","))
    policy["rules"] = [r for r in policy.get("rules", []) if r.get("id") not in drop]
    write_json(POLICY, policy)
    sync(policy.get("enabled", True))
    out({"ok": True})


def edit_proposal(kind, which, action=None):
    """Change the pending proposal before it's applied: one row's action, or
    drop rules from its remove list so they stay."""
    proposed = read_json(PROPOSED, None)
    if not isinstance(proposed, dict):
        fail("There's no proposal.")
    if kind == "set":
        if action not in ("block", "ask", "flag") or not re.fullmatch(r"r\d{1,4}(,r\d{1,4})*", which or ""):
            fail("Unknown rule or action.")
        ids = set(which.split(","))
        for rule in proposed.get("rules", []):
            if isinstance(rule, dict) and rule.get("id") in ids:
                rule["action"] = action
    else:
        if not re.fullmatch(r"\d{1,4}(,\d{1,4})*", which or ""):
            fail("Unknown rule.")
        drop = {int(i) for i in which.split(",")}
        proposed["remove"] = [r for i, r in enumerate(proposed.get("remove", [])) if i not in drop]
    if not proposed.get("rules") and not proposed.get("remove"):
        PROPOSED.unlink(missing_ok=True)       # nothing left to apply
    else:
        write_json(PROPOSED, proposed)
    out({"ok": True})


def set_key():
    try:
        key = str(json.loads(sys.stdin.readline() or "{}").get("key", "")).strip()
    except ValueError:
        fail("Couldn't read the key.")
    if not key:
        KEY_FILE.unlink(missing_ok=True)
        out({"ok": True, "hasKey": False})
    if len(key) > 300 or not re.fullmatch(r"[A-Za-z0-9_\-]+", key):
        fail("That doesn't look like an API key.")
    CONFIG.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(dir=CONFIG, prefix=".api-key.")
    with os.fdopen(fd, "w") as handle:
        handle.write(key + "\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, KEY_FILE)
    out({"ok": True, "hasKey": True})


def setup():
    uv = shutil.which("uv", path=os.environ.get("PATH", "") + os.pathsep + str(HOME / ".local/bin"))
    if not uv:
        fail("uv isn't installed, so the SDK can't be set up.")
    SHARE.mkdir(parents=True, exist_ok=True)
    steps = [[uv, "venv", "--quiet", str(VENV)],
             [uv, "pip", "install", "--quiet", "--python", str(VENV / "bin/python"), "anthropic"]]
    for step in steps:
        if (VENV / "bin/python").exists() and step[1] == "venv":
            continue
        result = subprocess.run(step, capture_output=True, text=True, timeout=600)
        if result.returncode != 0:
            fail("Setting up the SDK failed: " + (result.stderr or result.stdout).strip()[-300:])
    out({"ok": True})


def main():
    command = sys.argv[1] if len(sys.argv) > 1 else "status"
    try:
        if command == "status":
            status()
        elif command == "apply":
            apply()
        elif command in ("on", "off"):
            set_enabled(command == "on")
        elif command == "discard":
            PROPOSED.unlink(missing_ok=True)
            out({"ok": True})
        elif command == "remove-rule":
            remove_rule(sys.argv[2] if len(sys.argv) > 2 else "")
        elif command == "proposal-set":
            edit_proposal("set", sys.argv[2] if len(sys.argv) > 2 else "", sys.argv[3] if len(sys.argv) > 3 else "")
        elif command == "proposal-keep":
            edit_proposal("keep", sys.argv[2] if len(sys.argv) > 2 else "")
        elif command == "set-key":
            set_key()
        elif command == "setup":
            setup()
        elif command == "stage-policy":
            stage_policy(sys.argv[2] if len(sys.argv) > 2 else "")
        elif command == "remove-policy":
            remove_policy(sys.argv[2] if len(sys.argv) > 2 else "")
        elif command in ("govern", "ungovern"):
            set_governed(sys.argv[2] if len(sys.argv) > 2 else "", command == "govern")
        elif command == "set-drafter":
            set_drafter(sys.argv[2] if len(sys.argv) > 2 else "")
        else:
            fail(f"Unknown command {command!r}.")
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        fail(str(error)[:400])


if __name__ == "__main__":
    main()
