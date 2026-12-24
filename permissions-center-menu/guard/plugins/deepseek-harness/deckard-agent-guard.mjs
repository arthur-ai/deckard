// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard script about every tool call before DeepSeek Harness runs it.
import { spawn } from "node:child_process";

const AGENT = "deepseek-harness";
const PYTHON = "__PYTHON__";
const HOOK = "__HOOK__";

// Runs the guard script once. Anything but a clean answer is a deny.
function askGuard(payload) {
  return new Promise((resolve) => {
    const deny = (why) => resolve({ decision: "deny", reason: `Deckard's guard ${why}, so this was blocked.` });
    let out = "";
    try {
      const child = spawn(PYTHON, ["-I", HOOK, "--agent", AGENT], {
        stdio: ["pipe", "pipe", "ignore"],
        timeout: 10000,
        killSignal: "SIGKILL",
      });
      child.on("error", () => deny("could not start"));
      child.stdin.on("error", () => {});
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (text) => { out += text; });
      child.on("close", (code) => {
        if (code !== 0) return deny("failed or timed out");
        try {
          const answer = JSON.parse(out);
          if (!["allow", "deny", "ask"].includes(answer.decision)) return deny("gave no clear answer");
          resolve({ decision: answer.decision, reason: String(answer.reason || "Blocked by a Deckard policy.") });
        } catch {
          deny("gave no clear answer");
        }
      });
      child.stdin.end(JSON.stringify(payload));
    } catch {
      deny("could not start");
    }
  });
}

function workingDirectory(ctx, agent) {
  try {
    return ctx.get("workingDirectory").get(agent.session);
  } catch {
    return process.cwd();
  }
}

export const name = "deckard-agent-guard";

export function apply(ctx) {
  // `true` puts this listener first, so no other plugin can answer before it.
  ctx.on("tools/pre-execute", async (exec, next) => {
    const answer = await askGuard({
      tool_name: exec.name,
      tool_input: exec.arguments,
      cwd: workingDirectory(ctx, exec.agent),
      session_id: exec.agent?.session?.header?.id || "",
    });
    if (answer.decision === "deny") return { kind: "deny", reason: answer.reason };
    const rest = await next();
    // An ask with nobody to answer it is a denial in the harness itself.
    if (answer.decision === "ask" && rest.kind === "allow") return { kind: "ask", reason: answer.reason };
    return rest;
  }, true);
}
