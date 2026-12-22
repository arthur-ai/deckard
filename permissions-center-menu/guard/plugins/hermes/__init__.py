# deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
"""Asks Deckard before every Hermes tool call, and blocks what it refuses."""

import hashlib
import json
import os
import subprocess

PYTHON = "__PYTHON__"
HOOK = "__HOOK__"
TIMEOUT = 10


def _block(message):
    return {"action": "block", "message": message}


def _can_ask():
    """False when Hermes would approve by itself (--yolo, /yolo, approvals.mode: off)."""
    try:
        from approval.gate import is_approval_bypass_active  # newer Hermes
    except ImportError:
        from tools.approval import is_approval_bypass_active  # 0.21.x
    return not is_approval_bypass_active()


def _check(tool_name, args, session_id):
    call = {"tool_name": tool_name, "tool_input": args, "cwd": os.getcwd(), "session_id": session_id}
    text = json.dumps(call, default=str)
    done = subprocess.run(
        [PYTHON, "-I", HOOK, "--agent", "hermes"],
        input=text.encode("utf-8"), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=TIMEOUT)
    if done.returncode != 0:
        return _block("Deckard's guard failed, so this call is blocked.")
    answer = json.loads(done.stdout)
    decision, reason = answer.get("decision"), str(answer.get("reason") or "Blocked by Deckard.")
    if decision == "allow":
        return None
    if decision == "ask" and _can_ask():
        # The key covers this exact call, so "always" never approves a different one.
        key = "deckard:" + hashlib.sha256(text.encode("utf-8")).hexdigest()
        return {"action": "approve", "message": reason, "rule_key": key}
    if decision == "ask":
        return _block(reason + " (Hermes approvals are off, so nobody can be asked)")
    if decision == "deny":
        return _block(reason)
    return _block("Deckard's guard gave no readable answer, so this call is blocked.")


def _guard(tool_name="", args=None, session_id="", **_):
    # Hermes lets the call run if a hook raises, so every error has to become a block here.
    try:
        return _check(tool_name, args or {}, session_id or "")
    except Exception as error:
        return _block("Deckard's guard could not run (%s), so this call is blocked." % type(error).__name__)


def register(ctx):
    ctx.register_hook("pre_tool_call", _guard)
