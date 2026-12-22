// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard before every tool call an OpenClaw agent makes, and blocks what it refuses.
import { spawn } from "node:child_process";

const PYTHON = "__PYTHON__";
const HOOK = "__HOOK__";
const TIMEOUT_MS = 10000;

// Run the guard once. Anything but a clear answer counts as a deny.
function askGuard(call) {
  return new Promise((resolve) => {
    let out = "";
    let settled = false;
    let child;
    let timer;
    const finish = (answer) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(answer);
    };
    const fail = (why) => finish({ decision: "deny", reason: "Deckard's guard " + why + ", so this call is blocked." });
    try {
      child = spawn(PYTHON, ["-I", HOOK, "--agent", "openclaw"], { stdio: ["pipe", "pipe", "ignore"] });
      timer = setTimeout(() => {
        child.kill("SIGKILL");
        fail("timed out");
      }, TIMEOUT_MS);
      child.on("error", () => fail("could not start"));
      child.stdin.on("error", () => {});
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (chunk) => { out += chunk; });
      child.on("close", (code) => {
        if (code !== 0) return fail("failed");
        let answer;
        try { answer = JSON.parse(out); } catch { return fail("gave no readable answer"); }
        if (!answer || !["allow", "deny", "ask"].includes(answer.decision)) return fail("gave no readable answer");
        const reason = typeof answer.reason === "string" && answer.reason ? answer.reason : "Blocked by Deckard.";
        finish({ decision: answer.decision, reason });
      });
      child.stdin.end(JSON.stringify(call));
    } catch {
      clearTimeout(timer);
      if (child) child.kill("SIGKILL");
      fail("could not run");
    }
  });
}

export default {
  id: "deckard-guard",
  name: "Deckard guard",
  description: "Checks every tool call with Deckard before it runs.",
  register(api) {
    api.on("before_tool_call", async (event, ctx) => {
      // OpenClaw gives hooks no working folder; exec carries its own in params.workdir.
      const workdir = event.params && event.params.workdir;
      const answer = await askGuard({
        tool_name: event.toolName,
        tool_input: event.params,
        cwd: typeof workdir === "string" ? workdir : "",
        session_id: ctx.sessionId || ctx.sessionKey || "",
      });
      if (answer.decision === "allow") return undefined;
      if (answer.decision === "ask") {
        // OpenClaw blocks the call itself when no one can be asked, or no one answers in time.
        return {
          requireApproval: {
            title: ("Deckard: allow " + event.toolName + "?").slice(0, 80),
            description: answer.reason.slice(0, 500),
            severity: "warning",
            allowedDecisions: ["allow-once", "deny"],
          },
        };
      }
      return { block: true, blockReason: answer.reason };
    }, { priority: 1000, timeoutMs: 14000 });
  },
};
