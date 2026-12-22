#!/usr/bin/env python3
"""agent-guard: a hook that Claude Code, Codex and other agents run before each tool call.

Checks every tool call against ~/.config/agent-guard/policy.json and blocks,
asks about, or flags calls that touch protected paths. Deterministic: no
network, no LLM. Standard library only, so it starts fast.

    python3 -I hook.py --agent <id>   (tool call as JSON on stdin)

agents.json, beside this file, says how each agent names the parts of a tool
call and which answers it understands. Outcomes:
    allow  the call goes ahead
    flag   the same; logged and notified
    ask    the agent asks the person first. Some agents can't, and run the call
           when a hook answers "ask": there it becomes a block.
    block  the call doesn't run; the agent is told why

Fails closed: an unreadable policy or an internal error blocks the call. A
missing policy means the guard is off and every call is allowed.

Limits, by design: file-tool paths are checked exactly; shell commands are
free text, so the hook catches the usual ways of naming a path (quoting, ~,
$HOME, globs, cd, relative paths, symlinks) but not deliberate obfuscation
such as encoded paths or a script written in one call and run in the next.
"""

import glob
import json
import os
import re
import shlex
import subprocess
import sys
import time
from pathlib import Path

HOME = str(Path.home())
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "agent-guard"
STATE = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "agent-guard"
SHARE = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "agent-guard"
POLICY = CONFIG / "policy.json"
GOVERNED = CONFIG / "governed.json"                  # other agents, and where their hooks live
EVENTS = STATE / "events.jsonl"
CALLS = STATE / "calls.jsonl"                         # every call of an agent whose own logs Deckard doesn't read



def guard_source():
    """The folder apply.py installed this hook from (recorded in SHARE/source,
    resolved through symlinks), else the Omarchy plugin's own folder."""
    try:
        recorded = (SHARE / "source").read_text().strip()
        if recorded.startswith("/"):
            return Path(recorded)
    except OSError:
        pass
    return Path.home() / ".config/omarchy/plugins/thomas.tool-calls/guard"


PLUGIN_GUARD = guard_source()

MAX_EVENTS_BYTES = 5 * 1024 * 1024
MAX_CALLS_BYTES = 3 * 1024 * 1024
MAX_GLOB_RESULTS = 500
RANK = {"flag": 1, "ask": 2, "block": 3}

# Always on, whatever the policy says: agents may not rewrite the guard, read
# its API key, or quietly unhook it.
BUILTIN_RULES = [
    {"id": "builtin-key", "pattern": str(CONFIG / "api-key"), "access": "any", "action": "block",
     "reason": "the agent-guard API key"},
    {"id": "builtin-config", "pattern": str(CONFIG) + "/**", "access": "write", "action": "block",
     "reason": "agent-guard's own policy"},
    {"id": "builtin-share", "pattern": str(SHARE) + "/**", "access": "write", "action": "block",
     "reason": "the installed agent-guard hook"},
    {"id": "builtin-state", "pattern": str(STATE) + "/**", "access": "write", "action": "block",
     "reason": "agent-guard's event log"},
    {"id": "builtin-source", "pattern": str(PLUGIN_GUARD) + "/**", "access": "write", "action": "ask",
     "reason": "agent-guard's source"},
    {"id": "builtin-claude-settings", "pattern": "~/.claude/settings.json", "access": "write", "action": "ask",
     "reason": "Claude Code's hooks and permissions"},
    {"id": "builtin-codex-hooks", "pattern": "~/.codex/hooks.json", "access": "write", "action": "ask",
     "reason": "Codex's hooks"},
    {"id": "builtin-codex-config", "pattern": "~/.codex/config.toml", "access": "write", "action": "ask",
     "reason": "Codex's permissions"},
]

WRITE_TOOLS = {"Edit", "Write", "MultiEdit", "NotebookEdit", "apply_patch", "write_file", "edit_file"}
# Words in a tool's name that say it changes files, however the agent spells it:
# search_replace, StrReplace, fs_write, mcp__files__move_file.
WRITE_WORDS = {"edit", "write", "replace", "patch", "create", "delete", "remove", "move", "rename", "copy",
               "insert", "append", "mkdir", "overwrite", "truncate", "multiedit", "diff"}
RUN_WORDS = {"bash", "shell", "exec", "execute", "terminal", "command", "powershell", "pwsh"}
RECURSIVE_TOOLS = {"Grep", "Glob", "grep", "glob", "grep_search", "search_file_content", "search_files",
                   "search_codebase", "codebase_search"}
# Tools that take no file paths: their text (prompts, URLs, todo items) is
# never read as a path, so mentioning a protected path there is fine.
NON_FILE_TOOLS = {"WebFetch", "WebSearch", "TodoWrite", "Task", "Agent", "Skill", "AskUserQuestion",
                  "ToolSearch", "ExitPlanMode", "EnterPlanMode", "SendMessage", "ScheduleWakeup",
                  "update_plan", "web_search", "view_image"}
PATH_KEYS = ("file_path", "notebook_path", "path", "filePath", "file", "directory", "dir", "target",
             "source_path", "destination_path", "absolute_path", "target_file", "targetFile", "target_directory", "dir_path",
             "directory_path", "old_path", "new_path", "source", "destination", "rename", "Path", "AbsolutePath", "TargetFile", "DirectoryPath", "SearchPath", "SearchDirectory")
PATH_LISTS = ("files", "paths", "file_paths", "filePaths")
SHELL_KEYS = ("command", "cmd", "CommandLine", "check")      # check: Octomind's edits can run one after
WRITE_VERBS = {"rm", "rmdir", "mv", "cp", "tee", "truncate", "chmod", "chown", "ln", "dd", "install",
               "rsync", "shred", "unlink", "touch", "mkdir", "patch"}
# git commands that change files in the work tree (status, log, diff, grep only read).
GIT_WRITES = {"rm", "mv", "checkout", "switch", "restore", "reset", "clean", "apply", "am", "stash",
              "merge", "rebase", "pull", "cherry-pick", "revert", "clone", "init", "worktree", "submodule"}
# A redirection to a real file: "> out", ">> log", "&> all". Not "2>/dev/null" or ">&2".
REDIRECT = re.compile(r"(?:^|[^<>&\d-])\d*(?:&>|>>?|>\|)\s*([^\s&;|<>][^\s;|<>]*)")
DEV_STREAMS = {"/dev/null", "/dev/stdout", "/dev/stderr", "/dev/tty"}
RECURSIVE_VERBS = {"find", "rg", "fd", "tar", "zip", "rsync", "du", "tree", "ag", "ack"}
SHELL_SPLIT = re.compile(r"[;&|()<>=,:\s`]+")
# "<<EOF", "<<-'EOF'", '<< "END"'; not the "<<<" here-string.
HEREDOC = re.compile(r"(?<!<)<<(?!<)(-?)\s*(['\"]?)([A-Za-z_][A-Za-z0-9_]*)\2")
INTERPRETERS = re.compile(r"^(?:python[0-9.]*|bash|sh|zsh|dash|ksh|fish|node|deno|bun|perl|ruby|php|lua|osascript|tclsh)$")
# Path-like tokens in a heredoc body: split on quotes, brackets, spaces, commas...
BODY_SPLIT = re.compile(r"[\s'\"`()\[\]{},;=<>|&]+")


# ------------------------------------------------------------------ patterns

def expand(pattern):
    if pattern == "~" or pattern.startswith("~/"):
        return HOME + pattern[1:]
    return pattern


def glob_regex(pattern):
    """Gitignore-style glob to regex: ** spans directories, * and ? don't."""
    out, i, n = [], 0, len(pattern)
    while i < n:
        c = pattern[i]
        if pattern.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif pattern.startswith("**", i):
            out.append(".*")
            i += 2
        elif c == "*":
            out.append("[^/]*")
            i += 1
        elif c == "?":
            out.append("[^/]")
            i += 1
        elif c == "[":
            j = pattern.find("]", i + 1)
            if j == -1:
                out.append(re.escape(c))
                i += 1
            else:
                body = pattern[i + 1:j].replace("\\", "\\\\")
                if body.startswith("!"):
                    body = "^" + body[1:]
                out.append("[" + body + "]")
                i = j + 1
        else:
            out.append(re.escape(c))
            i += 1
    return "".join(out)


class Rule:
    def __init__(self, raw):
        self.id = str(raw.get("id") or raw.get("pattern"))
        self.pattern = str(raw["pattern"])
        self.access = raw.get("access") if raw.get("access") in ("any", "write") else "any"
        self.action = raw.get("action") if raw.get("action") in RANK else "block"
        self.reason = str(raw.get("reason") or "")[:200]
        # A short label shared by a rule's patterns ("SSH keys"); older rules have only a reason.
        self.name = str(raw.get("name") or ("Deckard itself" if self.id.startswith("builtin-") else "") or self.reason)[:80]
        expanded = expand(self.pattern)
        self.anywhere = expanded.startswith("**/")
        has_glob = any(ch in expanded for ch in "*?[")
        base = expanded.rstrip("/") or "/"
        if has_glob:
            regex = glob_regex(base)
            if base.endswith("/**"):   # "dir/**" also covers dir itself
                regex = glob_regex(base[:-3]) + "(?:/.*)?"
        else:                          # a plain path covers itself and anything inside
            regex = re.escape(base) + "(?:/.*)?"
        if self.anywhere:
            regex = "(?:.*/)?" + regex[len("(?:.*/)?"):]
        self.regex = re.compile(regex + r"\Z")
        prefix = re.split(r"[*?\[]", expanded, maxsplit=1)[0]
        self.root = os.path.normpath(prefix if prefix.endswith("/") or not has_glob else os.path.dirname(prefix)) \
            if prefix.startswith("/") else None
        # The most distinctive literal piece of the pattern, for shell text that
        # names the path in a way we can't resolve (variables, cd chains).
        pieces = [p for p in re.split(r"[/*?\[\]]+", expanded[len(HOME):] if expanded.startswith(HOME) else expanded) if p]
        pieces = [p for p in pieces if len(p) >= 4 and p not in ("home", "Documents", "config", ".config", "local", ".local", "share")]
        self.fragment = max(pieces, key=len) if pieces else None

    def matches(self, path):
        return bool(self.regex.match(path))

    def covers_descendant_of(self, directory):
        """True if a recursive operation over `directory` would reach this rule's files."""
        if self.root is None:
            return False
        directory = directory.rstrip("/") or "/"
        return self.root == directory or self.root.startswith(directory + "/" if directory != "/" else "/")


def load_rules():
    rules = [Rule(r) for r in BUILTIN_RULES]
    if GOVERNED.exists():
        for path in json.loads(GOVERNED.read_text()).get("paths", []):
            rules.append(Rule({"id": "builtin-governed", "pattern": str(path), "access": "write", "action": "ask",
                               "reason": "where agent-guard is hooked into another agent"}))
    if not POLICY.exists():
        return rules, False
    data = json.loads(POLICY.read_text())      # a broken policy raises: fail closed
    if not isinstance(data, dict) or not isinstance(data.get("rules"), list):
        raise ValueError("policy has no rules list")
    if data.get("enabled") is False:
        return rules, False
    for raw in data["rules"][:500]:
        if isinstance(raw, dict) and isinstance(raw.get("pattern"), str) and raw["pattern"].strip():
            rules.append(Rule(raw))
    return rules, True


# ------------------------------------------------------------------ candidates

def variants(path):
    """The path as written, normalized, and with symlinks resolved."""
    out = {os.path.normpath(path)}
    try:
        out.add(os.path.realpath(path))
    except (OSError, ValueError):
        pass
    return out


def absolutize(token, bases):
    token = token.replace("${HOME}", HOME).replace("$HOME", HOME)
    if token == "~" or token.startswith("~/"):
        token = HOME + token[1:]
    if token.startswith("/"):
        return [token]
    return [os.path.join(b, token) for b in bases]


def expand_globs(path):
    if not any(ch in path for ch in "*?["):
        return [path]
    try:
        found = glob.glob(path, recursive=True)[:MAX_GLOB_RESULTS]
    except (OSError, ValueError, re.error):
        found = []
    return found + [path]


class Target:
    def __init__(self, path, write, recursive, fuzzy=False):
        self.path, self.write, self.recursive, self.fuzzy = path, write, recursive, fuzzy


def git_writes(words):
    """True if a git command in the line changes files: its subcommand is the
    first word after "git" that isn't an option (or the value of -C / -c)."""
    for i, word in enumerate(words):
        if os.path.basename(word) != "git":
            continue
        j = i + 1
        while j < len(words) and words[j].startswith("-"):
            j += 2 if words[j] in ("-C", "-c", "--git-dir", "--work-tree") else 1
        if j < len(words) and words[j] in GIT_WRITES:
            return True
    return False


def split_heredocs(command):
    """The command line without its heredoc bodies, and each body with whether
    an interpreter (python, bash, node...) on its line runs it as code."""
    lines, bodies = [], []
    pending = []                       # (delimiter, strip_tabs, runs_code) still to read
    body, current = [], None
    for line in command.split("\n"):
        if current is not None:
            delimiter, strip_tabs, runs = current
            if (line.lstrip("\t") if strip_tabs else line) == delimiter:
                bodies.append(("\n".join(body), runs))
                body, current = [], (pending.pop(0) if pending else None)
            else:
                body.append(line)
            continue
        lines.append(line)
        found = list(HEREDOC.finditer(line))
        if found:
            try:
                words = shlex.split(line[:found[0].start()], comments=False, posix=True)
            except ValueError:
                words = line[:found[0].start()].split()
            runs = any(INTERPRETERS.match(os.path.basename(w)) for w in words)
            pending = [(m.group(3), m.group(1) == "-", runs) for m in found]
            current = pending.pop(0)
    if current is not None:            # unterminated: still a body
        bodies.append(("\n".join(body), current[2]))
    return "\n".join(lines), bodies


def body_targets(body, runs_code, write, bases):
    """Paths a heredoc body names. Each is checked as an exact path, never as a
    folder to search through, so code and prose ("//" comments, regexes, "/")
    can't look like a scan of the disk. A body run as code may write anywhere
    it names; one fed to a plain command (cat > file) writes only as the
    command line does."""
    targets = []
    for token in set(BODY_SPLIT.split(body)):
        if not token.strip("/.") or len(token) > 1000:
            continue
        if not (token.startswith(("/", "~", "$HOME", "${HOME}")) or (runs_code and ("/" in token or "." in token))):
            continue
        for path in absolutize(token, bases):
            targets.append(Target(path, write or runs_code, False))
    return targets


def shell_targets(command, cwd):
    """Paths a shell command line refers to, with whether it may write."""
    if isinstance(command, list):
        command = " ".join(str(c) for c in command)
    full = str(command)
    # Heredoc bodies are text or code, not arguments: they're checked apart below.
    command, bodies = split_heredocs(full)
    try:
        words = shlex.split(command, comments=False, posix=True)
    except ValueError:
        words = command.split()
    pieces = []
    for word in words:
        pieces.append(word)
        # Pieces cut out of a longer word ("s/a/b/", "x=/") that are only
        # slashes and dots aren't paths; "/" counts only as a word of its own.
        pieces += [p for p in SHELL_SPLIT.split(word) if p and p != word and p.strip("/.")]
    verbs = {os.path.basename(w) for w in words}
    write = bool(verbs & WRITE_VERBS) or git_writes(words) or "sed -i" in command or "perl -i" in command
    # A redirect writes only its own target: "grep -r x ~/src > out" reads ~/src.
    redirected = [t for t in (m.group(1).strip("'\"") for m in REDIRECT.finditer(command)) if t not in DEV_STREAMS]
    recursive = bool(verbs & RECURSIVE_VERBS) or bool(re.search(r"\s-[a-zA-Z]*[rR]", command))

    bases = [cwd]
    for i, word in enumerate(words[:-1]):
        if word in ("cd", "pushd"):
            bases += absolutize(words[i + 1], [cwd])

    targets = []
    for piece in pieces:
        if not piece or piece.startswith("-") and "=" not in piece:
            continue
        if piece.startswith("-") and "=" in piece:
            piece = piece.split("=", 1)[1]
        if "/" not in piece and "." not in piece and "~" not in piece and "*" not in piece:
            continue                    # plain words: commands, flags, numbers
        for path in absolutize(piece, bases):
            for found in expand_globs(path):
                targets.append(Target(found, write, recursive))
    for name in redirected:
        for path in absolutize(name, bases):
            for found in expand_globs(path):
                targets.append(Target(found, True, False))
    for body, runs_code in bodies:
        targets += body_targets(body, runs_code, write, bases)
    return targets, full


PATCHED = re.compile(r"^(?:\*\*\* (?:Add|Update|Delete) File: |\*\*\* Move to: |@@:open |--- (?:a/)?|\+\+\+ (?:b/)?)([^\t\n]+)", re.M)


def patch_targets(text, cwd):
    """The files a patch names, in Codex's format, a unified diff or Oh My Pi's."""
    out = []
    for m in PATCHED.finditer(text):
        name = m.group(1).strip()
        for path in absolutize(name, [cwd]):
            out.append(Target(path, True, False))
    return out


def walk_strings(value, depth=0):
    if depth > 6:
        return
    if isinstance(value, str):
        yield value
    elif isinstance(value, list):
        for v in value[:200]:
            yield from walk_strings(v, depth + 1)
    elif isinstance(value, dict):
        for v in list(value.values())[:200]:
            yield from walk_strings(v, depth + 1)


def tool_words(tool):
    """The words in a tool's own name: "mcp__files__moveFile" is {"move", "file"}."""
    name = re.sub(r"([a-z0-9])([A-Z])", r"\1 \2", re.split(r"__|[./:]", tool)[-1])
    return {w for w in re.split(r"[^A-Za-z0-9]+", name.lower()) if w}


def path_values(value, depth=0, named=False):
    """The strings under a path's key, however deep: {"files": [{"path": "a"}]}."""
    if depth > 6:
        return
    if isinstance(value, str):
        if named and value and "\n" not in value and len(value) < 4096:
            yield value[7:] if value.startswith("file://") else value
            lines = re.sub(r":\d[\d,:+-]*$", "", value)
            if lines != value:         # "a.py:10-20"
                yield lines
            if "|" in value:           # several in one string
                yield from (v.strip() for v in value.split("|") if v.strip())
    elif isinstance(value, list):
        for v in value[:200]:
            yield from path_values(v, depth + 1, named)
    elif isinstance(value, dict):
        for k, v in list(value.items())[:200]:
            yield from path_values(v, depth + 1, k in PATH_KEYS or k in PATH_LISTS)


def collect_targets(tool, tool_input, cwd):
    targets, shell_text = [], ""
    if not isinstance(tool_input, dict):
        tool_input = {"input": tool_input}
    kind = category(tool)
    write = kind == "edit"
    recursive = tool in RECURSIVE_TOOLS
    folder = next((tool_input[k] for k in ("workdir", "Cwd", "cwd") + (("directory", "dir_path") if kind == "run" else ())
                   if isinstance(tool_input.get(k), str) and tool_input[k]), cwd)

    # Codex sends a patch as the "command": the files it names count, not the text it writes.
    commands = [tool_input[k] for k in SHELL_KEYS
                if tool_input.get(k) and not str(tool_input[k]).lstrip().startswith("*** Begin Patch")]
    if commands and isinstance(tool_input.get("args"), list):
        commands.append(tool_input["args"])
    if not commands and kind == "run":
        commands = list(walk_strings(tool_input))      # a shell tool whose key we don't know
    for command in commands:
        found, text = shell_targets(command, absolutize(folder, [cwd])[0])
        targets += found
        shell_text += text + "\n"

    named = list(path_values(tool_input))
    for value in named:
        for path in absolutize(value, [cwd]):
            targets.append(Target(path, write, recursive))
            if tool in ("Glob", "glob") and isinstance(tool_input.get("pattern"), str):
                for found in expand_globs(os.path.join(path, tool_input["pattern"])):
                    targets.append(Target(found, False, False))
    if recursive and not named:
        targets.append(Target(cwd, False, True))   # Grep/Glob with no path search the project

    recognized = bool(targets) or bool(shell_text)
    for text in walk_strings(tool_input):
        if "*** Begin Patch" in text or "patch" in tool_words(tool) or (write and not recognized):
            patched = patch_targets(text, cwd)
            targets += patched
            recognized = recognized or bool(patched)
    if write and not recognized:
        # An edit that names its file in a way we don't know: anything in it could be the file.
        for text in walk_strings(tool_input):
            targets += body_targets(text, True, True, [cwd])

    # Tools we don't know (MCP servers and the like): any path-looking string in
    # their input counts. Known tools are left alone here, so the text an edit
    # writes or a comment that mentions a path doesn't trip a rule.
    if tool.startswith("mcp__") or (not recognized and tool not in NON_FILE_TOOLS):
        for text in walk_strings(tool_input):
            text = text.strip()
            pathlike = "/" in text or text.startswith("~") or (kind == "read" and "." in text and " " not in text)
            if pathlike and "\n" not in text and len(text) < 1000:
                for path in absolutize(text, [cwd]):
                    targets.append(Target(path, write, False))
    return targets, shell_text


# ------------------------------------------------------------------ decision

def decide(rules, targets, shell_text):
    hits = []
    for target in targets:
        paths = variants(target.path)
        for rule in rules:
            if rule.access == "write" and not target.write:
                continue
            if any(rule.matches(p) for p in paths):
                hits.append((rule, target.path, rule.action))
            elif target.recursive and not rule.anywhere and any(rule.covers_descendant_of(p) for p in paths):
                hits.append((rule, target.path, rule.action))
    if shell_text:
        named = {h[0].id for h in hits}
        for rule in rules:
            if rule.id in named or not rule.fragment or rule.id.startswith("builtin-"):
                continue
            if rule.access == "write" and not any(t.write for t in targets):
                continue
            if rule.fragment in shell_text:
                # Named but not resolvable: ask rather than block.
                action = "ask" if rule.action == "block" else rule.action
                hits.append((rule, rule.fragment, action))
    return hits


# An agent's own names for its tools come from agents.json; these are for the rest.
READ_TOOLS = {"Read", "Grep", "Glob", "LS", "NotebookRead", "read", "read_file", "view_image", "list_dir",
              "grep", "glob", "find", "search", "list_files"}
RUN_TOOLS = {"Bash", "BashOutput", "KillShell", "shell", "local_shell", "exec_command", "write_stdin",
             "unified_exec", "shell_command"}


def category(tool):
    """read | run | edit | other: what kind of action a tool call is."""
    named = AGENT_TOOLS.get(tool)
    if named:
        return named
    if tool in WRITE_TOOLS:
        return "edit"
    if tool in READ_TOOLS:
        return "read"
    if tool in RUN_TOOLS:
        return "run"
    if tool in NON_FILE_TOOLS:
        return "other"
    words = tool_words(tool)
    if words & WRITE_WORDS:
        return "edit"
    if not tool.startswith("mcp__") and words & RUN_WORDS:
        return "run"
    return "other"


def bounded(value, depth=0):
    """The tool's input, cut down to log: short strings, few items, shallow."""
    if depth > 4:
        return "…"
    if isinstance(value, str):
        return value if len(value) <= 2000 else value[:2000] + "…"
    if isinstance(value, list):
        return [bounded(v, depth + 1) for v in value[:30]]
    if isinstance(value, dict):
        return {str(k)[:80]: bounded(v, depth + 1) for k, v in list(value.items())[:30]}
    return value if isinstance(value, (int, float, bool)) or value is None else str(value)[:200]


def event_id(ts):
    return f"{ts}-{os.getpid()}"


def log_event(agent, name, payload, tool, hits, outcome, ts):
    try:
        STATE.mkdir(parents=True, exist_ok=True)
        if EVENTS.exists() and EVENTS.stat().st_size > MAX_EVENTS_BYTES:
            EVENTS.replace(EVENTS.with_suffix(".jsonl.1"))
        worst = max(hits, key=lambda h: RANK[h[2]])
        tool_input = bounded(payload.get("tool_input"))
        text = json.dumps(tool_input)
        event = {
            "id": event_id(ts),
            "ts": ts,
            "agent": agent,
            "agentName": name,
            "tool": str(tool)[:80],
            "category": category(tool),
            "outcome": outcome,
            "rules": sorted({h[0].pattern for h in hits})[:10],
            "ruleIds": sorted({h[0].id for h in hits})[:10],
            # The rule that decided: its name, pattern and action.
            "rule": {"name": worst[0].name, "pattern": worst[0].pattern, "action": worst[0].action,
                     "id": worst[0].id},
            "targets": sorted({str(h[1])[:300] for h in hits})[:10],
            "target": str(worst[1])[:300],
            "session": str(payload.get("session_id") or "")[:80],
            "cwd": str(payload.get("cwd") or "")[:300],
            "transcript": str(payload.get("transcript_path") or "")[:500],
            "toolUseId": str(payload.get("tool_use_id") or "")[:120],
            "mode": str(payload.get("permission_mode") or "")[:40],
            "input": tool_input if len(text) <= 8000 else {"truncated": text[:8000]},
        }
        fd = os.open(EVENTS, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        with os.fdopen(fd, "a") as handle:
            handle.write(json.dumps(event) + "\n")
    except OSError:
        pass


def one_line(tool_input):
    """A call in one short line: its command, path or query. Nothing else of
    the input is kept, such as the text an edit writes."""
    if isinstance(tool_input, dict):
        for key in SHELL_KEYS + ("commands",):
            value = tool_input.get(key)
            if value and not str(value).lstrip().startswith("*** Begin Patch"):
                return " ".join(" ".join(walk_strings(value)).split())[:300]
    path = next(path_values(tool_input), None)
    if path is None:
        path = next((m.group(1).strip() for text in walk_strings(tool_input) for m in PATCHED.finditer(text)), None)
    if path is None and isinstance(tool_input, dict):
        path = next((tool_input[k] for k in ("pattern", "query", "url") if isinstance(tool_input.get(k), str)), "")
    return " ".join(str(path or "").split())[:300]


def processes():
    """{pid: (parent, start, name)}. macOS has no /proc, so ps is asked there."""
    if sys.platform != "darwin":
        return None
    listed = subprocess.run(["/bin/ps", "-axo", "pid=,ppid=,lstart=,comm="], env={"LC_ALL": "C"}, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, timeout=2).stdout.decode("utf-8", "replace")
    rows = (line.split(None, 7) for line in listed.splitlines())      # lstart is five words
    return {int(r[0]): (int(r[1]), " ".join(r[2:7]), os.path.basename(r[7])) for r in rows if len(r) == 8}


def agent_process(agent):
    """The process the agent runs in, as [pid, when it started], so the Agents
    page can tell whether this session is still open. Skips the shell, and
    Maki's little Python, that started this script."""
    try:
        table, pid = processes(), os.getppid()
        for _ in range(6):
            if table is not None:
                parent, start, name = table[pid]
            else:
                head, rest = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)
                parent, start, name = int(rest.split()[1]), rest.split()[19], head.split("(", 1)[1]
            name = name.lstrip("-")
            if name not in ("sh", "bash", "dash", "zsh", "fish") and not (agent == "maki" and name.lower().startswith("python")):
                return [pid, start] if pid > 1 else None
            pid = parent
    except (OSError, ValueError, KeyError, IndexError, subprocess.SubprocessError):
        pass
    return None


def log_call(agent, spec, payload, tool, outcome, ts):
    """Claude Code and Codex keep logs collect.py reads. For the other agents
    this record is what the Agents and Tool calls pages show."""
    if agent in ("claude", "codex") or spec.get("partly") or payload.get("recheck"):
        return            # partly: Claude Code itself inside another app, which writes its own log
    try:
        STATE.mkdir(parents=True, exist_ok=True)
        if CALLS.exists() and CALLS.stat().st_size > MAX_CALLS_BYTES:
            CALLS.replace(CALLS.with_suffix(".jsonl.1"))
        call = {"ts": ts, "id": event_id(ts), "agent": agent, "agentName": spec["name"], "tool": str(tool)[:80],
                "category": category(tool), "text": one_line(payload.get("tool_input")),
                "cwd": str(payload.get("cwd") or "")[:300], "session": str(payload.get("session_id") or "")[:80],
                "process": agent_process(agent), "outcome": outcome}
        with os.fdopen(os.open(CALLS, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600), "a") as handle:
            handle.write(json.dumps(call) + "\n")
    except Exception:
        pass              # keeping a record must never decide a call


def describe(tool, target, outcome):
    """One line for the notification: "Tried to read ~/.ssh/id_ed25519"."""
    kind = category(tool)
    present = {"read": "read", "edit": "edit", "run": "run a command on"}.get(kind, f"use {tool} on")
    past = {"read": "Read", "edit": "Edited", "run": "Ran a command on"}.get(kind, f"Used {tool} on")
    if outcome == "block":
        return f"Tried to {present} {target}"
    if outcome == "ask":
        return f"Wants to {present} {target}"
    return f"{past} {target}. It went ahead."


def notify(name, tool, hits, outcome, ts):
    verb = {"block": "Blocked", "ask": "Asked about", "flag": "Flagged"}[outcome]
    worst = max(hits, key=lambda h: RANK[h[2]])
    target = str(worst[1])
    if target.startswith(HOME):
        target = "~" + target[len(HOME):]
    # Paths come from the agent: escape markup, and never let the text start
    # with "-" where the notifier would read it as an option.
    body = describe(str(tool)[:60], target[:160], outcome) + (f"\nRule: {worst[0].name}" if worst[0].name else "")
    title = f"{verb}: {name}"
    if sys.platform == "darwin":
        # Title and body go in as arguments, never into the script's source.
        command = ["osascript", "-e", "on run argv", "-e",
                   "display notification (item 2 of argv) with title (item 1 of argv)" + (
                       ' sound name "Basso"' if outcome == "block" else ""),
                   "-e", "end run", title, body]
    else:
        body = body.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
        command = ["omarchy-notification-send", "-u", "normal" if outcome != "block" else "critical",
                   # The owl icon apply.py installs; the glyph shows if it's missing.
                   "-i", "agent-guard-symbolic", "-g", "󰒃", "--app-name", "agent-guard", title, body,
                   # A click opens this action in the window. The id is ours: digits and a dash.
                   "--exec", "omarchy-shell", "-q", "shell", "summon", "thomas.tool-calls",
                   json.dumps({"page": "guarded", "event": event_id(ts)})]
    try:
        subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError:
        pass


# ------------------------------------------------------------------ the agents

AGENT_TOOLS = {}                       # this agent's own tool names -> read | edit | run
CLAUDE = {"name": "Claude Code",
          "deny": {"exit": 2, "stderr": "REASON"},
          "ask": {"exit": 0, "stdout": {"hookSpecificOutput": {
              "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": "REASON"}}}}


def load_agents():
    return json.loads((Path(__file__).resolve().parent / "agents.json").read_text())["agents"]


def host_agent(agents, agent, payload):
    """Some agents also run the hooks in Claude Code's settings. They give
    themselves away by a key in the message or a variable in the environment."""
    if agent != "claude":
        return agent
    for ident, spec in agents.items():
        signs = spec.get("host") or {}
        if any(key in payload for key in signs.get("keys", [])) or any(os.environ.get(v) for v in signs.get("env", [])):
            return ident
    return agent


def dig(payload, path):
    """payload["toolCall"]["name"] for "toolCall.name"; "$NAME" is an environment variable."""
    if path.startswith("$"):
        return os.environ.get(path[1:])
    for key in path.split("."):
        payload = payload.get(key) if isinstance(payload, dict) else None
    return payload


def cut_input(text, tool):
    """The input of a call too long for the agent to pass on whole. The path
    usually comes first and survives; without one, or for a command, what was
    cut could be anything."""
    found = {k: json.loads(v) for k, v in re.findall(r'"(path|file_path|filePath)"\s*:\s*("(?:[^"\\]|\\.)*")', text)}
    if not found or category(tool) == "run" or "patch" in tool:
        raise ValueError("the call is too long to check")
    return found


def read_call(raw, spec):
    """The message as {tool_name, tool_input, cwd, session_id, ...}, whatever
    this agent calls them."""
    payload = dict(raw)
    for ours, theirs in (spec.get("input") or {}).items():
        payload[ours] = next((v for v in (dig(raw, t) for t in ([theirs] if isinstance(theirs, str) else theirs))
                              if v not in (None, "")), None)
    if isinstance(payload.get("cwd"), list):
        payload["cwd"] = next((c for c in payload["cwd"] if isinstance(c, str)), None)
    if isinstance(payload.get("tool_input"), str):
        try:
            payload["tool_input"] = json.loads(payload["tool_input"])
        except ValueError:
            if payload["tool_input"].endswith("...[truncated]"):
                payload["tool_input"] = cut_input(payload["tool_input"], str(payload.get("tool_name")))
            # else free text: checked as it is
    if not payload.get("tool_name"):
        raise ValueError("the call names no tool")
    if raw.get("toolInputTruncated") and category(str(payload["tool_name"])) != "read":     # Grok
        raise ValueError("the call is too long to check")
    tool_input = payload.get("tool_input")
    if isinstance(tool_input, dict):
        if isinstance(tool_input.get("Arguments"), dict) and tool_input.get("ToolName"):
            # Antigravity's one tool for every MCP server: check the tool it calls.
            payload["tool_name"] = f"mcp__{tool_input.get('ServerName')}__{tool_input['ToolName']}"
            payload["tool_input"] = tool_input["Arguments"]
        elif tool_input.get("command") == "view" and category(str(payload["tool_name"])) == "edit":
            AGENT_TOOLS[payload["tool_name"]] = "read"        # one tool that both views and edits
    return payload


def fill(value, reason):
    if isinstance(value, dict):
        return {k: fill(v, reason) for k, v in value.items()}
    return value.replace("REASON", reason) if isinstance(value, str) else value


def answer(spec, verdict, reason=""):
    """Say allow, ask or deny the way this agent understands; the exit code."""
    reply = fill(spec.get(verdict) or (CLAUDE["deny"] if verdict == "deny" else {}), reason)
    if reply.get("stdout") is not None:
        print(json.dumps(reply["stdout"]))
    if reply.get("stderr"):
        sys.stderr.write(reply["stderr"] + "\n")
    return reply.get("exit", 0)


def main():
    agent = "claude"
    if "--agent" in sys.argv:
        i = sys.argv.index("--agent")
        agent = sys.argv[i + 1] if i + 1 < len(sys.argv) else agent
    spec = CLAUDE
    try:
        text = sys.stdin.read()
        agents = load_agents()
        # Codewhale leaves the message empty and sets environment variables.
        raw = dict(os.environ) if agents.get(agent, {}).get("fromEnvironment") else json.loads(text or "{}")
        agent = host_agent(agents, agent, raw)
        spec = agents[agent]
        for kind, names in (spec.get("tools") or {}).items():
            AGENT_TOOLS.update({name: kind for name in names})
        payload = read_call(raw, spec)
        tool = str(payload["tool_name"])
        cwd = str(payload.get("cwd") or os.getcwd())
        rules, enabled = load_rules()
        targets, shell_text = collect_targets(tool, payload.get("tool_input"), cwd)
        hits = decide(rules, targets, shell_text)
    except Exception as error:
        return answer(spec, "deny", f"agent-guard could not check this call, so it was blocked to be safe "
                      f"({type(error).__name__}: {error}). Ask the user to check the agent-guard policy.")
    ts = int(time.time() * 1000)
    if not hits:
        log_call(agent, spec, payload, tool, "", ts)
        return answer(spec, "allow")

    outcome = max((h[2] for h in hits), key=RANK.get)
    # An agent that can't ask would run the call instead, so it is stopped.
    cannot_ask = outcome == "ask" and not spec.get("ask")
    if cannot_ask:
        outcome = "block"
    log_call(agent, spec, payload, tool, outcome, ts)
    log_event(agent, spec["name"], payload, tool, hits, outcome, ts)
    notify(spec["name"], tool, hits, outcome, ts)
    worst = max(hits, key=lambda h: RANK[h[2]])
    why = f"{worst[0].pattern}" + (f" ({worst[0].reason})" if worst[0].reason else "")
    if cannot_ask:
        return answer(spec, "deny", f"Blocked by agent-guard: this may touch a protected path, {why}, which needs the user's "
                      f"approval, and {spec['name']} can't ask for it here. Do not try another way to reach it; tell the user, "
                      "who can do it themselves or change the rule in Deckard.")
    if outcome == "block":
        return answer(spec, "deny", f"Blocked by agent-guard: this touches a protected path, {why}. "
                      "Do not try another way to reach it; ask the user if you need it.")
    if outcome == "ask":
        return answer(spec, "ask", f"agent-guard: this may touch a protected path, {why}.")
    return answer(spec, "allow")


if __name__ == "__main__":
    sys.exit(main())
