// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard before every tool call the model makes, and blocks what it refuses.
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
      child = spawn(PYTHON, ["-I", HOOK, "--agent", "oh-my-pi"], { stdio: ["pipe", "pipe", "ignore"] });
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

export default function (pi) {
  pi.on("tool_call", async (event, ctx) => {
    const answer = await askGuard({
      tool_name: event.toolName,
      tool_input: event.input,
      cwd: ctx.cwd,
      session_id: ctx.sessionManager.getSessionId(),
    });
    if (answer.decision === "allow") return undefined;
    if (answer.decision === "ask") {
      if (!ctx.hasUI) return { block: true, reason: answer.reason + " (nobody to ask in this mode)" };
      // The guard names the call in its reason; the tool name is added so the prompt is never blank.
      const yes = await ctx.ui.confirm("Deckard: allow " + event.toolName + "?", answer.reason);
      return yes === true ? undefined : { block: true, reason: "Not approved. " + answer.reason };
    }
    return { block: true, reason: answer.reason };
  });
}
