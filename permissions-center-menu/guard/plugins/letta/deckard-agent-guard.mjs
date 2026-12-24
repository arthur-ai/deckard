// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard script about every tool call before Letta Code runs it.
import { spawn } from "node:child_process";

const AGENT = "letta";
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

export default function activate(letta) {
  if (!letta.capabilities.permissions) return;

  // Letta checks twice: before its approval prompt, and again right before running.
  // The second check cannot prompt, so calls already put to the user are remembered.
  const asked = new Set();

  return letta.permissions.register({
    id: "deckard-agent-guard",
    description: "Deckard's policies for this machine.",
    async check(event) {
      const answer = await askGuard({
        tool_name: event.toolName,
        tool_input: event.args,
        cwd: event.cwd,
        session_id: event.conversationId || "",
        recheck: event.phase === "execution",      // the same call again: not listed twice
      });
      const id = event.toolCallId;
      if (event.phase === "execution") {
        const wasAsked = id !== null && asked.delete(id);
        if (answer.decision === "allow" || (answer.decision === "ask" && wasAsked)) return undefined;
        return { decision: "deny", reason: answer.reason };
      }
      // No opinion on allow, so Letta's own permission rules still apply.
      if (answer.decision === "allow") return undefined;
      if (answer.decision === "ask" && id) {
        asked.add(id);
        return { decision: "alwaysAsk", reason: answer.reason };
      }
      return { decision: "deny", reason: answer.reason };
    },
  });
}
