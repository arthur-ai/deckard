#!/usr/bin/env python3
"""Translate a plain-language description of what agents must stay away from
into an agent-guard policy proposal, with one model call: the Claude API, or
the Claude Code or Codex command line, signed in as the person already is.

Reads one JSON line on stdin: {"description": "...", "drafter": "api"|"claude"|"codex"}.
The live rules go along as context, so a description can add rules, change
one (same pattern), or take rules away (the proposal's "remove" list).
Writes ~/.config/agent-guard/proposed.json and prints it; on failure prints
{"error": "..."} and exits 1. Nothing is enforced until apply.py runs.

Credentials for "api": ~/.config/agent-guard/api-key when it exists, otherwise
the SDK's own lookup (ANTHROPIC_API_KEY, or a profile from `ant auth login`).
"api" runs under the private venv at ~/.local/share/agent-guard/venv; the
command-line drafters need only python3. They run with no tools, no hooks and
no saved session, in an empty private folder, and their answer is checked the
same way as the API's.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "agent-guard"
PROPOSED = CONFIG / "proposed.json"
POLICY = CONFIG / "policy.json"
KEY_FILE = CONFIG / "api-key"
MODEL = "claude-opus-5-5"
MAX_DESCRIPTION = 4000
MAX_RULES = 100
CLI_TIMEOUT = 300
HOME = Path.home()
# GUI sessions often start with a short PATH, so look where these get installed too.
CLI_DIRS = [HOME / ".local/bin", HOME / ".local/state/omarchy/agent-accounts/bin", HOME / ".claude/local",
            HOME / ".npm-global/bin", HOME / ".bun/bin", Path("/opt/homebrew/bin"), Path("/usr/local/bin"), Path("/usr/bin")]

SYSTEM = """You turn a person's plain-language description of files and folders that AI coding agents (Claude Code, Codex) must not touch into a precise policy of path patterns.

Pattern syntax (gitignore-style globs):
- "~/" is the person's home folder. Use it for anything under home; never guess the home folder's absolute path.
- Absolute paths start with "/".
- "**/" at the start matches in any folder, anywhere on disk: "**/.env" is every file named .env.
- "*" matches within one path segment, "?" one character, "**" any number of folders.
- A path with no wildcard covers that file or folder and everything inside it. "dir/**" does the same.
Every pattern must start with "~/", "/" or "**/".

For each rule choose:
- access: "any" blocks reading and writing; "write" only blocks changes (the agent may still read). Use "write" only when the person says reading is fine.
- action: "block" stops the tool call. Use "ask" only if the person wants to be asked first, and "flag" only if they want to be told without stopping anything. Default to "block".
- name: a short label for what the rule protects, two or three words in the person's language ("SSH keys", "Tax documents"). Rules that protect the same thing share one name, so give every pattern of one thing exactly the same name. Keep an existing rule's name when you change it.
- reason: a few words saying what the rule protects, in the person's language.

Be specific but complete: cover common variants the person clearly means (for "SSH keys", the whole ~/.ssh folder; for ".env files", also .env.local and the like with "**/.env*"). Do not invent folders the person did not describe, and do not add rules that would block ordinary project work (source code, build output) unless asked.

When something is ambiguous (a folder whose location you can't know, a name that could match too much), still write your best rule and say what to check in notes.

The person may already have rules; they are listed after the description. Your rules are added to those. The person can also take rules away ("agents can go in Downloads again", "drop the .env rule"): put the exact pattern of each existing rule to drop in remove, copied character for character from the list. To loosen or tighten an existing rule instead, return a rule with the same pattern; it replaces the old one. Never put a pattern in remove that isn't in the list. Leave rules or remove empty when the person only adds or only takes away.

Put a one-sentence plain summary of what this change does in summary."""

SCHEMA = {
    "type": "object",
    "properties": {
        "summary": {"type": "string"},
        "rules": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "access": {"type": "string", "enum": ["any", "write"]},
                    "action": {"type": "string", "enum": ["block", "ask", "flag"]},
                    "name": {"type": "string"},
                    "reason": {"type": "string"},
                },
                "required": ["pattern", "name", "access", "action", "reason"],
                "additionalProperties": False,
            },
        },
        "remove": {"type": "array", "items": {"type": "string"}},
        "notes": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["summary", "rules", "remove", "notes"],
    "additionalProperties": False,
}

PATTERN_OK = re.compile(r"^(~/|/|\*\*/)[^\x00-\x1f]*$")


def fail(message):
    print(json.dumps({"error": message}))
    sys.exit(1)


def clean(text, limit):
    return "".join(ch for ch in str(text) if ch.isprintable())[:limit]


def validate(data):
    """Keep only well-formed rules; the model's output is still checked here."""
    rules, rejected = [], []
    for raw in data.get("rules", [])[:MAX_RULES]:
        pattern = clean(raw.get("pattern", ""), 300).strip()
        if not PATTERN_OK.match(pattern) or "/../" in pattern + "/" or pattern in ("/", "/**", "~/", "~/**", "**/*", "**"):
            rejected.append(pattern)
            continue
        rules.append({
            "id": f"r{len(rules) + 1}",
            "pattern": pattern,
            "access": raw.get("access") if raw.get("access") in ("any", "write") else "any",
            "action": raw.get("action") if raw.get("action") in ("block", "ask", "flag") else "block",
            "name": clean(raw.get("name", "") or raw.get("reason", ""), 60).strip(),
            "reason": clean(raw.get("reason", ""), 160),
        })
    notes = [clean(n, 400) for n in data.get("notes", [])[:20]]
    if rejected:
        notes.append("Left out patterns that were too broad or malformed: " + ", ".join(p or "(empty)" for p in rejected[:10]))
    return rules, notes


def current_rules():
    """The live policy's rules (only well-formed ones)."""
    try:
        rules = json.loads(POLICY.read_text()).get("rules", [])
    except (OSError, ValueError, AttributeError):
        return []
    return [r for r in rules[:500] if isinstance(r, dict) and isinstance(r.get("pattern"), str) and r["pattern"]]


def with_existing(description, existing):
    """The description, plus the rules already in force. New rules are added to
    those, a rule for a pattern that already has one replaces it, and patterns
    in remove are taken away."""
    lines = [f"- {clean(r['pattern'], 300)} (name {clean(r.get('name') or r.get('reason'), 60)}, access {clean(r.get('access'), 10)}, {clean(r.get('action'), 10)})"
             for r in existing[:MAX_RULES]]
    if not lines:
        return description + "\n\n---\nThere are no rules yet, so remove stays empty."
    return (description + "\n\n---\nRules already in force, kept unless you change or remove them:\n" + "\n".join(lines) +
            "\nReturn only rules that are new or that change one of these, and the patterns to remove. "
            "Don't repeat rules that stay the same.")


def removals(data, existing, rules, notes):
    """The live rules the model asked to take away: only exact patterns that are
    in the policy, and not ones it also returned a new rule for."""
    by_pattern = {r["pattern"]: r for r in existing}
    replaced = {r["pattern"] for r in rules}
    out, unknown = [], []
    for raw in data.get("remove", [])[:MAX_RULES]:
        pattern = clean(raw, 300).strip()
        if pattern in replaced or any(r["pattern"] == pattern for r in out):
            continue
        if pattern in by_pattern:
            r = by_pattern[pattern]
            out.append({"pattern": pattern,
                        "access": r.get("access") if r.get("access") in ("any", "write") else "any",
                        "action": r.get("action") if r.get("action") in ("block", "ask", "flag") else "block",
                        "name": clean(r.get("name") or r.get("reason", ""), 60),
                        "reason": clean(r.get("reason", ""), 160)})
        else:
            unknown.append(pattern)
    if unknown:
        notes.append("Couldn't find these rules to remove: " + ", ".join(p or "(empty)" for p in unknown[:10]))
    return out


def find_cli(name):
    path = os.environ.get("PATH", "") + os.pathsep + os.pathsep.join(str(d) for d in CLI_DIRS)
    return shutil.which(name, path=path)


def draft_api(prompt):
    """One Claude API call. Returns (data, model)."""
    try:
        import anthropic
    except ImportError:
        fail("The Anthropic SDK isn't set up. Set it up under Anthropic API, or draft with Claude Code or Codex.")
    key = KEY_FILE.read_text().strip() if KEY_FILE.exists() else None
    try:
        client = anthropic.Anthropic(api_key=key, timeout=120) if key else anthropic.Anthropic(timeout=120)
    except anthropic.AnthropicError:
        fail("No API key. Add one under API key, or sign in with 'ant auth login'.")

    try:
        response = client.beta.messages.create(
            model=MODEL,
            max_tokens=16000,
            system=SYSTEM,
            messages=[{"role": "user", "content": prompt}],
            output_config={
                "effort": "high",
                "format": {"type": "json_schema", "schema": SCHEMA},
            },
            betas=["server-side-fallback-2026-07-01"],
            fallbacks="default",
        )
    except anthropic.AuthenticationError:
        fail("The API key was rejected. Check it under API key.")
    except anthropic.PermissionDeniedError:
        fail("This API key can't use the model.")
    except anthropic.RateLimitError:
        fail("Rate limited by the API. Try again in a minute.")
    except anthropic.BadRequestError as error:
        fail(f"The API refused the request: {clean(error.message, 300)}")
    except anthropic.APIStatusError as error:
        fail(f"API error {error.status_code}. Try again later.")
    except anthropic.APIConnectionError:
        fail("Couldn't reach the API. Check the network connection.")
    except TypeError as error:
        # The SDK raises this when it finds no credentials at all.
        if "authentication" not in str(error):
            raise
        fail("No API key. Add one under API key, or sign in with 'ant auth login'.")
    except anthropic.AnthropicError as error:
        # Raised before any request when no credentials can be found.
        fail("No API key. Add one under API key, or sign in with 'ant auth login'."
             if "key" in str(error).lower() or "credential" in str(error).lower() or "auth" in str(error).lower()
             else f"Couldn't call the API: {clean(error, 300)}")

    if response.stop_reason == "refusal":
        fail("The model declined this description. Try rephrasing it.")
    if response.stop_reason == "max_tokens":
        fail("The description produced too many rules. Try splitting it up.")
    text = next((b.text for b in response.content if b.type == "text"), "")
    try:
        return json.loads(text), clean(getattr(response, "model", MODEL), 60)
    except ValueError:
        fail("The model's answer wasn't valid JSON. Try again.")


def run_cli(name, command, prompt, workdir):
    try:
        return subprocess.run(command, input=prompt, capture_output=True, text=True, timeout=CLI_TIMEOUT, cwd=workdir)
    except subprocess.TimeoutExpired:
        fail(f"{name} took too long to answer. Try again.")
    except OSError as error:
        fail(f"Couldn't start {name}: {clean(error, 200)}")


def cli_error(name, result):
    lines = (result.stderr or result.stdout or "").strip().splitlines()
    tail = clean(lines[-1], 240) if lines else ""
    return f"{name} couldn't draft rules" + (f": {tail}" if tail else ". Check that it's installed and signed in.")


def draft_claude(prompt):
    """Claude Code in print mode, with no tools, hooks, MCP servers or skills.
    Returns (data, model)."""
    cli = find_cli("claude")
    if not cli:
        fail("Claude Code isn't installed, or isn't on the PATH.")
    with tempfile.TemporaryDirectory(prefix="agent-guard-") as workdir:
        result = run_cli("Claude Code", [
            cli, "-p", "--output-format", "json", "--json-schema", json.dumps(SCHEMA),
            "--system-prompt", SYSTEM, "--model", "opus", "--effort", "high",
            "--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--no-chrome",
            "--no-session-persistence", "--exclude-dynamic-system-prompt-sections",
            "--settings", json.dumps({"disableAllHooks": True}),
        ], prompt, workdir)
    try:
        answer = json.loads(result.stdout)
    except ValueError:
        fail(cli_error("Claude Code", result))
    if not isinstance(answer, dict) or answer.get("is_error") or not isinstance(answer.get("structured_output"), dict):
        message = clean(answer.get("result", ""), 240) if isinstance(answer, dict) else ""
        fail(f"Claude Code couldn't draft rules: {message}" if message else cli_error("Claude Code", result))
    models = list(answer.get("modelUsage") or {})
    return answer["structured_output"], clean("Claude Code" + (f" ({models[0]})" if models else ""), 60)


def draft_codex(prompt):
    """Codex exec, ephemeral, in a read-only sandbox, without the person's own
    config (so no MCP servers or hooks). Returns (data, model)."""
    cli = find_cli("codex")
    if not cli:
        fail("Codex isn't installed, or isn't on the PATH.")
    with tempfile.TemporaryDirectory(prefix="agent-guard-") as workdir:
        schema_file = Path(workdir) / "schema.json"
        answer_file = Path(workdir) / "answer.json"
        schema_file.write_text(json.dumps(SCHEMA))
        result = run_cli("Codex", [
            cli, "exec", "--ephemeral", "--ignore-user-config", "--sandbox", "read-only",
            "--skip-git-repo-check", "--cd", workdir, "--color", "never",
            "-c", 'approval_policy="never"', "-c", 'model_reasoning_effort="high"',
            "--output-schema", str(schema_file), "--output-last-message", str(answer_file), "-",
        ], SYSTEM + "\n\nDo not run any commands or read any files: answer from the text below only.\n\n" + prompt, workdir)
        text = answer_file.read_text() if answer_file.exists() else ""
    if result.returncode != 0 or not text.strip():
        fail(cli_error("Codex", result))
    try:
        data = json.loads(text)
    except ValueError:
        fail("Codex's answer wasn't valid JSON. Try again.")
    model = re.search(r"^model: *(\S+)", result.stderr or "", re.M)
    return data, clean("Codex" + (f" ({model.group(1)})" if model else ""), 60)


DRAFTERS = {"api": draft_api, "claude": draft_claude, "codex": draft_codex}


def write_private(path, payload):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=path.name + ".")
    with os.fdopen(fd, "w") as handle:
        json.dump(payload, handle, indent=2)
        handle.write("\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)


def main():
    try:
        request = json.loads(sys.stdin.readline() or "{}")
    except ValueError:
        fail("Couldn't read the description.")
    description = clean(request.get("description", ""), MAX_DESCRIPTION).strip()
    if not description:
        fail("Describe what agents should stay away from first.")

    drafter = request.get("drafter", "api")
    if drafter not in DRAFTERS:
        fail("Unknown way to draft rules.")

    existing = current_rules()
    data, model = DRAFTERS[drafter](with_existing(description, existing))
    if not isinstance(data, dict):
        fail("The model's answer wasn't the expected shape. Try again.")

    rules, notes = validate(data)
    remove = removals(data, existing, rules, notes)
    if not rules and not remove:
        fail("No usable rules came out of that description. Try naming the files or folders more directly.")
    proposal = {
        "version": 1,
        "description": description,
        "summary": clean(data.get("summary", ""), 400),
        "rules": rules,
        "remove": remove,
        "notes": notes,
        "model": model,
        "createdAt": int(time.time() * 1000),
    }
    write_private(PROPOSED, proposal)
    print(json.dumps(proposal))


if __name__ == "__main__":
    main()
