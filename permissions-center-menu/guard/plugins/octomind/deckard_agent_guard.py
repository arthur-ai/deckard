# deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
# Octomind plugin: asks Deckard's guard about every tool call, over JSON-RPC lines on stdin/stdout.
# Octomind runs the call when a plugin fails to answer, so every problem here is answered with a deny.
import json
import os
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor

PYTHON = "__PYTHON__"
HOOK = "__HOOK__"
HOOK_TIMEOUT = 10  # seconds for one guard run
ANSWER_TIMEOUT = 60  # seconds Octomind waits without hearing from us
PROGRESS_EVERY = 5  # seconds between "still working" messages

write_lock = threading.Lock()
hooks = ThreadPoolExecutor(max_workers=8)


def send(message):
    line = json.dumps({"jsonrpc": "2.0", **message}) + "\n"
    with write_lock:
        sys.stdout.buffer.write(line.encode("utf-8"))
        sys.stdout.buffer.flush()


def check(call, params):
    """Return None to allow one call, or the reason to block it."""
    payload = {
        "tool_name": call.get("tool"),
        "tool_input": call.get("arguments"),
        "cwd": params.get("workdir"),
        "session_id": params.get("session_id"),
    }
    try:
        done = subprocess.run(
            [PYTHON, "-I", HOOK, "--agent", "octomind"],
            input=json.dumps(payload).encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=HOOK_TIMEOUT,
        )
        if done.returncode != 0:
            return "Deckard's guard failed, so this call was blocked."
        answer = json.loads(done.stdout)
        decision = answer["decision"]
        reason = str(answer.get("reason") or "")
    except subprocess.TimeoutExpired:
        return "Deckard's guard took too long, so this call was blocked."
    except Exception:
        return "Deckard's guard could not be run, so this call was blocked."
    if decision == "allow":
        return None
    if decision == "deny":
        return reason or "Blocked by Deckard."
    if decision == "ask":
        # Octomind gives plugins no way to ask the user, so "ask" blocks.
        return "Blocked by Deckard: this needs the user's approval, and Octomind cannot ask. " + reason
    return "Deckard's guard gave an unknown answer, so this call was blocked."


def tool_before(request_id, params):
    done = threading.Event()

    def keep_alive():
        while not done.wait(PROGRESS_EVERY):
            send({"method": "progress", "params": {"id": request_id}})

    threading.Thread(target=keep_alive, daemon=True).start()
    try:
        # Calls that Octomind already denied will not run, so they are not checked.
        calls = [call for call in params["calls"] if not call.get("denied")]
        reasons = list(hooks.map(lambda call: check(call, params), calls))
        deny = [{"call_id": call["id"], "reason": why} for call, why in zip(calls, reasons) if why]
    finally:
        done.set()
    send({"id": request_id, "result": {"deny": deny} if deny else {}})


def initialize(request_id):
    send({"id": request_id, "result": {
        "protocol": 1,
        "plugin": {"name": "deckard-agent-guard", "version": "1"},
        "subscribe": ["tool.before"],
        "timeouts": {"tool.before": ANSWER_TIMEOUT},
    }})


def main():
    for line in sys.stdin.buffer:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if not isinstance(message, dict) or message.get("id") is None:
            continue  # a notification, which must not be answered
        request_id, method = message["id"], message.get("method")
        if method == "initialize":
            initialize(request_id)
        elif method == "tool.before":
            # In its own thread: sessions share this process and their requests overlap.
            threading.Thread(target=tool_before, args=(request_id, message.get("params") or {}), daemon=True).start()
        else:
            send({"id": request_id, "result": {}})
    os._exit(0)  # Octomind closed the pipe


main()
