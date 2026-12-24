// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard before every Cline tool call. Cline drops a plugin hook after 3 s and
// then runs the tool, so the guard must answer (or be blocked) before that.
import { spawn } from "node:child_process";

const PYTHON = "__PYTHON__";
const HOOK = "__HOOK__";
const AGENT = "cline";
const TIMEOUT_MS = 2500;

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

let cwd = "";
let sessionId = "";

export default {
  name: "deckard-agent-guard",
  manifest: { capabilities: ["hooks"] },
  // Cline loads a fresh copy of this file for each session, so these are per session.
  setup(_api, ctx) {
    cwd = ctx?.cwd ?? ctx?.workspaceInfo?.rootPath ?? "";
    sessionId = ctx?.session?.sessionId ?? "";
  },
  hooks: {
    async beforeTool({ snapshot, toolCall, input }) {
      const { decision, reason } = await askGuard({
        tool_name: toolCall.toolName,
        tool_input: input ?? {},
        cwd,
        session_id: sessionId || snapshot?.conversationId || "",
      });
      if (decision === "allow") return undefined;
      // Cline approves its own prompts silently when auto-approve is on, so "ask" blocks too.
      const why = reason || "Blocked by a Deckard policy.";
      return { skip: true, reason: decision === "ask" ? `Needs a person's approval, which Deckard cannot ask for in Cline: ${why}` : why };
    },
  },
};
