// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard before every Kilo Code tool call; throwing stops that call.
import { spawn } from "node:child_process";

const PYTHON = "__PYTHON__";
const HOOK = "__HOOK__";
const AGENT = "kilo-code";
const TIMEOUT_MS = 10000;

// Runs the guard on one tool call. Anything but a clear answer comes back as "deny".
function askGuard(call) {
  return new Promise((resolve) => {
    const deny = (reason) => resolve({ decision: "deny", reason });
    let child;
    try {
      child = spawn(PYTHON, ["-I", HOOK, "--agent", AGENT], { stdio: ["pipe", "pipe", "ignore"] });
    } catch (error) {
      deny(`Deckard's guard could not start: ${error}`);
      return;
    }
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      deny("Deckard's guard took too long to answer.");
    }, TIMEOUT_MS);
    let out = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => (out += chunk));
    child.stdin.on("error", () => {}); // the exit code below tells the story
    child.on("error", (error) => {
      clearTimeout(timer);
      deny(`Deckard's guard could not start: ${error.message}`);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code !== 0) return deny(`Deckard's guard failed (exit ${code}).`);
      try {
        const answer = JSON.parse(out);
        if (["allow", "deny", "ask"].includes(answer.decision)) return resolve(answer);
      } catch {}
      deny("Deckard's guard gave an answer that could not be read.");
    });
    child.stdin.end(JSON.stringify(call));
  });
}

export default {
  id: "deckard-agent-guard",
  server: async ({ directory }) => ({
    "tool.execute.before": async (input, output) => {
      const { decision, reason } = await askGuard({
        tool_name: input.tool,
        tool_input: output.args ?? {},
        cwd: directory,
        session_id: input.sessionID,
      });
      if (decision === "allow") return;
      // Kilo gives plugins no way to ask the person, so "ask" blocks too.
      const why = reason || "Blocked by a Deckard policy.";
      throw new Error(decision === "ask" ? `Needs a person's approval, which Deckard cannot ask for in Kilo Code: ${why}` : why);
    },
  }),
};
