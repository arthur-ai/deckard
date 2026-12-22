// deckard agent-guard (installed by Deckard; remove it from Deckard's Agents page)
// Asks Deckard's guard before every tool call that Amp runs on this machine.
import { spawn } from "node:child_process"

const PYTHON = "__PYTHON__"
const HOOK = "__HOOK__"
const TIMEOUT_MS = 10000

// Runs the guard once. Anything but a clear answer is a deny.
function guard(call: unknown): Promise<{ decision: string; reason: string }> {
  return new Promise((resolve) => {
    const deny = (why: string) =>
      resolve({ decision: "deny", reason: "Deckard's guard " + why + ", so this call was blocked." })
    try {
      const body = JSON.stringify(call)
      const child = spawn(PYTHON, ["-I", HOOK, "--agent", "amp"], { stdio: ["pipe", "pipe", "ignore"] })
      const timer = setTimeout(() => {
        deny("timed out")
        child.kill("SIGKILL")
      }, TIMEOUT_MS)
      let out = ""
      child.stdout.setEncoding("utf8")
      child.stdout.on("data", (text: string) => (out += text))
      child.stdin.on("error", () => {})
      child.on("error", () => {
        clearTimeout(timer)
        deny("could not start")
      })
      child.on("close", (code: number | null) => {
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

export default function (amp: any) {
  amp.on("tool.call", async (event: any, ctx: any) => {
    try {
      const root = amp.system.workspaceRoot
      const { decision, reason } = await guard({
        tool_name: event.tool,
        tool_input: event.input,
        cwd: root ? amp.helpers.filePathFromURI(root) : process.cwd(),
        session_id: event.thread.id,
      })
      if (decision === "allow") return { action: "allow" }
      if (decision === "deny") return { action: "reject-and-continue", message: reason }
      // confirm() throws when nobody can see it (for example `amp -x`), which blocks below.
      const yes = await ctx.ui.confirm({
        title: "Deckard: allow " + event.tool + "?",
        message: reason,
        confirmButtonText: "Allow",
      })
      if (yes === true) return { action: "allow" }
      return { action: "reject-and-continue", message: "The user refused this call. " + reason }
    } catch {
      return { action: "reject-and-continue", message: "Deckard's guard could not check or confirm this call, so it was blocked." }
    }
  })
}
