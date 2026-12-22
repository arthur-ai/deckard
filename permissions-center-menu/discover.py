#!/usr/bin/env python3
"""Find the AI agents installed on this machine, with ai-detection-spec.

https://github.com/arthur-ai/ai-detection-spec does the work. Its scanner lists
what is on the machine through osquery, which has to be installed, and its matcher
says which of that is an agent in its catalog. This script fetches one pinned
release of it, runs it and shapes the answer for the Agents page.

The release's files are downloaded from GitHub on the first scan and kept in
~/.cache/deckard. Each is checked against its hash before every use. After that a
scan uses no network. To move to a newer release, change VERSION and the hashes,
all from the same release (GitHub lists each file's SHA-256).

Prints one JSON object on stdout. On failure it is {"error": ...}: "osquery" when
that isn't installed, "download", or "scan".

  discover.py           scan now, save the result and print it
  discover.py --last    the saved result of the last scan, or {} before the first
"""

import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path

sys.dont_write_bytecode = True      # for the matcher's import below

VERSION = "0.20.1"
SCANNER = "ai-detection-spec-%s.sh" % ("darwin" if sys.platform == "darwin" else "linux")
SHA256 = {
    "ai-detection-spec-linux.sh": "74550f2a0e5f927f0deeaaae79bd86b757becc0f04e4771430694e594ebb377b",
    "ai-detection-spec-darwin.sh": "074f52814f3d7dca3e5b2e41a67f08ddcc5920196fc0e94cda7d22890a27fda7",
    "classify": "8b64f9124ddc18f6a27c94ebb487ade9bcb592c6deb6307e80cadcad76677e53",
    "catalog.json": "c3fde1ee67b5a76e7f7ea1f1ecfba55e48367390b610578b8a75b3eacb872d27",
}
URL = "https://github.com/arthur-ai/ai-detection-spec/releases/download/v%s/%s"
CACHE = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "deckard" / "ai-detection-spec" / VERSION
STATE = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "deckard" / "discovered.json"

WATCHED = {"claude-code", "codex-cli"}      # already rows of their own on the Agents page
SCAN_SECONDS = 90


class Failed(Exception):
    pass


def have_osquery():
    """The places the spec's scanner looks, in its order."""
    paths = [os.environ.get("OSQI", ""), "/usr/local/bin/osqueryi",
             "/opt/osquery/lib/osquery.app/Contents/MacOS/osqueryi", "/usr/bin/osqueryi"]
    return any(p and os.access(p, os.X_OK) for p in paths) or shutil.which("osqueryi") is not None


def intact(path):
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest() == SHA256[path.name]
    except OSError:
        return False


def release_file(name):
    path = CACHE / name
    if intact(path):
        return path
    CACHE.mkdir(parents=True, exist_ok=True)
    folder = CACHE / ("download.%d" % os.getpid())
    folder.mkdir()
    try:
        partial = folder / name
        done = subprocess.run(["curl", "-fsSL", "--proto", "=https", "--max-time", "60", "--max-filesize", "5000000",
                               URL % (VERSION, name), "-o", str(partial)],
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if done.returncode != 0 or not intact(partial):
            raise Failed("download")
        partial.replace(path)
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    return path


def docker_asleep():
    """Whether Docker is stopped but its socket is there, so that systemd would
    start it for the scanner's question. Looking must not start it."""
    return (sys.platform != "darwin" and os.path.exists("/var/run/docker.sock")
            and not os.path.exists("/run/docker.pid"))


def evidence():
    """The scanner's rows. `--write` reads each source by itself, so one that this
    osquery can't read costs only its own rows: Arch's has no Debian package table,
    and in the scanner's other modes that fails everything."""
    asleep = docker_asleep()
    scanner_path = release_file(SCANNER)
    # The walk through every project folder can take minutes, too long for a button.
    # One second is the least it accepts; stopped, it is listed as not checked. It
    # mostly finds agent frameworks, but an agent installed only in a project is missed.
    env = dict(os.environ, PROJECTS_SCAN_TIMEOUT="1")
    with tempfile.TemporaryDirectory(prefix="deckard-") as folder:
        command = ["bash", str(scanner_path), "--write", folder + "/inventory.json"]
        if asleep:
            command += ["--socket", folder + "/none"]
        # Its own process group, so that a scan stopped for time leaves nothing running.
        scanner = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL, start_new_session=True, env=env)
        try:
            out, _ = scanner.communicate(timeout=SCAN_SECONDS)
            rows = json.loads(out.decode("utf-8", "replace")) if scanner.returncode == 0 else None
        except subprocess.TimeoutExpired:
            os.killpg(scanner.pid, signal.SIGTERM)
            scanner.communicate()
            raise Failed("scan")
        except ValueError:
            rows = None
    if not isinstance(rows, list):
        raise Failed("scan")

    def settle(source, outcome):
        for r in rows:
            if r.get("kind") == "scan" and r.get("id") == source:
                r["extra"] = outcome
    if asleep:
        settle("containers", "requires:docker-running")
    if not os.path.exists("/var/lib/dpkg/status") and not os.path.exists("/var/lib/rpm"):
        settle("packages-linux", "absent")      # neither package manager is used here
    return rows


def match(rows, matcher_path, catalog_path):
    # Imported, not run: run as a program it needs two more packages and sends telemetry.
    loader = SourceFileLoader("classify", str(matcher_path))
    matcher = module_from_spec(spec_from_loader("classify", loader))
    loader.exec_module(matcher)
    # schema=None skips the check that needs a package; the hash already vouches for the file.
    catalog, routes = matcher.from_document(json.loads(catalog_path.read_text(encoding="utf-8")), schema=None)
    findings, _, gaps, *_ = matcher.classify(rows, catalog, routes)
    agents, _, _ = matcher.split(findings)      # not the frameworks and MCP servers it also finds
    rank, live = matcher.kind_rank(routes), matcher.Registry(routes).live_kinds
    out = []
    for ident, hits in agents.items():
        if ident in WATCHED:
            continue
        found = [r for _, r in hits]
        about = matcher.describe(found, rank, [bool(m.get("superseded")) for m, _ in hits], live)
        out.append({"id": ident, "name": hits[0][0]["name"], "type": hits[0][0]["classification"],
                    "version": about.get("version") or "",
                    "running": any(r["kind"] in live for r in found),
                    # Only a settings folder: it may be left from an agent since removed.
                    "traceOnly": all(m["route"] == "state_dirs" for m, _ in hits),
                    "evidence": [{"route": m["route"], "id": r["id"], "path": r.get("loc", "")} for m, r in hits[:12]]})
    out.sort(key=lambda a: (not a["running"], a["traceOnly"], a["name"].lower()))
    return {"agents": out, "gaps": [{"source": g["id"], "reason": g["extra"]} for g in gaps],
            "known": len(catalog["agents"])}


def last():
    try:
        saved = json.loads(STATE.read_text(encoding="utf-8"))
        return saved if isinstance(saved["agents"], list) else {}
    except (OSError, ValueError, KeyError, TypeError):
        return {}


def scan():
    if not have_osquery():
        raise Failed("osquery")
    matcher, catalog = release_file("classify"), release_file("catalog.json")
    result = {"scannedAt": int(time.time() * 1000), "specVersion": VERSION, **match(evidence(), matcher, catalog)}
    before = last()
    known = {a.get("id") for a in before.get("agents", [])}
    for agent in result["agents"]:
        agent["new"] = bool(before) and agent["id"] not in known
    STATE.parent.mkdir(parents=True, exist_ok=True)
    partial = STATE.with_name("%s.%d" % (STATE.name, os.getpid()))
    partial.write_text(json.dumps(result), encoding="utf-8")
    partial.replace(STATE)
    return result


if __name__ == "__main__":
    try:
        print(json.dumps(last() if "--last" in sys.argv[1:] else scan()))
    except Failed as e:
        print(json.dumps({"error": str(e)}))
        sys.exit(1)
    except (Exception, SystemExit):     # the matcher exits on a catalog it can't read
        print(json.dumps({"error": "scan"}))
        sys.exit(1)
