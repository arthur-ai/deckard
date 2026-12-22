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
MARK = "agent-guard/hook.py"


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
            {"matcher": "*", "hooks": [{"type": "command", "command": hook_command("claude"), "timeout": 10}]})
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
        SHARE.mkdir(parents=True, exist_ok=True)
        # The data first: the hook blocks every call when it can't read it.
        shutil.copy2(AGENTS_SRC, SHARE / AGENTS_SRC.name)
        shutil.copy2(HOOK_SRC, HOOK_DST)
        os.chmod(HOOK_DST, 0o700)
        # The hook protects its own source from agents: tell it where that is.
        (SHARE / "source").write_text(str(HOOK_SRC.parent) + "\n")
        install_icon()
    sync_claude(rules, enabled, applied)
    sync_codex(enabled)
    write_json(APPLIED, applied)


# ------------------------------------------------------------------ commands

def find_cli(name):
    path = os.environ.get("PATH", "") + os.pathsep + os.pathsep.join(str(d) for d in CLI_DIRS)
    return shutil.which(name, path=path)


def drafters():
    """Which ways of drafting rules can work here."""
    return {"api": (VENV / "bin/python").exists(), "claude": bool(find_cli("claude")), "codex": bool(find_cli("codex"))}


def drafter(available):
    """The chosen drafter; with no choice saved, the API for anyone already set
    up for it, otherwise the first command line that's installed."""
    settings = read_json(SETTINGS, {})
    chosen = settings.get("drafter") if isinstance(settings, dict) else None
    if chosen in DRAFTERS:
        return chosen
    if KEY_FILE.exists() or available["api"]:
        return "api"
    return next((d for d in ("claude", "codex") if available[d]), "api")


def set_drafter(name):
    if name not in DRAFTERS:
        fail("Unknown way to draft rules.")
    settings = read_json(SETTINGS, {})
    settings = settings if isinstance(settings, dict) else {}
    settings["drafter"] = name
    write_json(SETTINGS, settings)
    out({"ok": True, "drafter": name})


def status():
    policy = read_json(POLICY, None)
    proposed = read_json(PROPOSED, None)
    available = drafters()
    out({
        "enabled": bool(isinstance(policy, dict) and policy.get("enabled", True) and hook_registered(CLAUDE_SETTINGS) | hook_registered(CODEX_HOOKS)),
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

MAC = sys.platform == "darwin"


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
        elif command == "set-drafter":
            set_drafter(sys.argv[2] if len(sys.argv) > 2 else "")
        else:
            fail(f"Unknown command {command!r}.")
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        fail(str(error)[:400])


if __name__ == "__main__":
    main()
