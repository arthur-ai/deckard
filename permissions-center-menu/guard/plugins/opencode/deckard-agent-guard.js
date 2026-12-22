// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard before every tool call. OpenCode 1.x runs server(), OpenCode 2.x runs setup().
import { spawn } from "node:child_process"

const PYTHON = "__PYTHON__"
const HOOK = "__HOOK__"
const TIMEOUT_MS = 10000
const ASK_ACTION = "deckard_guard"

// Runs the guard once. Anything but a clear answer is a deny.
function guard(call) {
  return new Promise((resolve) => {
    const deny = (why) => resolve({ decision: "deny", reason: "Deckard's guard " + why + ", so this call was blocked." })
    try {
      const body = JSON.stringify(call)
      const child = spawn(PYTHON, ["-I", HOOK, "--agent", "opencode"], { stdio: ["pipe", "pipe", "ignore"] })
      const timer = setTimeout(() => {
        deny("timed out")
        child.kill("SIGKILL")
      }, TIMEOUT_MS)
      let out = ""
      child.stdout.setEncoding("utf8")
      child.stdout.on("data", (text) => (out += text))
      child.stdin.on("error", () => {})
      child.on("error", () => {
        clearTimeout(timer)
        deny("could not start")
      })
      child.on("close", (code) => {
        clearTimeout(timer)
        if (code !== 0) return deny("failed")
        try {
          const answer = JSON.parse(out)
          if (!["allow", "deny", "ask"].includes(answer.decision)) return deny("gave no decision")
          resolve({ decision: answer.decision, reason: String(answer.reason || "Blocked by Deckard.") })
        } catch {
          deny("gave an unreadable answer")
        }
      })
      child.stdin.end(body)
    } catch {
      deny("could not run")
    }
  })
}

export default {
  id: "deckard-agent-guard",

  // OpenCode 2.x: throwing rejects the call; permission.assert shows OpenCode's own prompt and waits.
  async setup(ctx) {
    await ctx.permission.hook("evaluate", (event) => {
      if (event.action !== ASK_ACTION) return
      event.effect = "ask"
      event.message = event.metadata?.reason
    })
    await ctx.tool.hook("execute.before", async (event) => {
      const { decision, reason } = await guard({
        tool_name: event.tool,
        tool_input: event.input,
        cwd: ctx.location.directory,
        session_id: event.sessionID,
      })
      if (decision === "allow") return
      if (decision === "ask" && typeof ctx.permission.assert === "function") {
        await ctx.permission.assert({
          sessionID: event.sessionID,
          agent: event.agent,
          action: ASK_ACTION,
          resources: [event.tool + ": " + reason],
          metadata: { reason },
          source: { type: "tool", messageID: event.messageID, id: event.id },
        })
        return
      }
      throw new Error(reason)
    })
  },

  // OpenCode 1.x: throwing blocks the call. A 1.x plugin cannot open a prompt, so "ask" blocks too.
  async server({ directory }) {
    return {
      "tool.execute.before": async (input, output) => {
        const { decision, reason } = await guard({
          tool_name: input.tool,
          tool_input: output.args,
          cwd: directory,
          session_id: input.sessionID,
        })
        if (decision !== "allow") throw new Error(reason)
      },
    }
  },
}
