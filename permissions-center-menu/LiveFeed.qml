import QtQuick
import Quickshell.Io

// The newest tool calls across agents, from `collect.py --live`, refreshed
// every couple of seconds while `active`. Everything in a call comes from an
// agent's log (tool names, commands, paths), so it is bounded and kept to
// known values here and drawn as plain text by the page.
Item {
  id: root
  visible: false

  property bool active: false
  property int interval: 2000
  // One agent's calls only (an id from `collect.py --agents`), one harness's
  // (claude, codex or another agent the guard is in), or everyone's.
  property string agent: ""
  property var calls: []
  property real generatedAt: 0
  property bool failed: false
  // Ids that arrived in the latest refresh, set before `calls` so each new
  // row knows it is new when it is created. Nothing is new on the first load.
  property var fresh: ({})
  property var known: ({})
  property bool primed: false
  readonly property bool loading: proc.running
  property string lastText: ""

  readonly property string scriptPath: {
    var url = String(Qt.resolvedUrl("collect.py"))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  property string asked: ""            // the agent the running request is for
  function refresh() { if (!proc.running) { asked = agent; proc.running = true } }

  function text(value, limit) {
    return typeof value === "string" ? value.slice(0, limit) : ""
  }
  function oneOf(value, allowed, fallback) { return allowed.indexOf(value) !== -1 ? value : fallback }

  function sanitize(c) {
    c = c || {}
    var g = c.guard && typeof c.guard === "object" ? c.guard : null
    var outcome = g ? oneOf(g.outcome, ["block", "ask", "flag"], "") : ""
    return {
      id: text(c.id, 80),
      ts: Math.max(0, Math.min(Number(c.ts) || 0, 1e15)),
      agent: /^[a-z0-9][a-z0-9-]{0,39}$/.test(String(c.agent)) ? String(c.agent) : "other",
      agentName: text(c.agentName, 80),
      tool: text(c.tool, 80),
      category: oneOf(c.category, ["read", "run", "edit", "other"], "other"),
      text: text(c.text, 300),
      project: text(c.project, 300),
      status: oneOf(c.status, ["running", "done", "failed", "blocked", "allowed", "unknown"], "unknown"),
      agentId: text(c.agentId, 120),
      guard: outcome ? { outcome: outcome, event: /^[0-9]{10,16}-[0-9a-z]{1,12}$/.test(String(g.event)) ? String(g.event) : "",
                         rule: text(g.rule, 80) } : null
    }
  }

  onActiveChanged: if (active) refresh()
  // A different agent: start over, so its rows don't flash as new.
  onAgentChanged: { calls = []; lastText = ""; known = ({}); fresh = ({}); primed = false; if (active) refresh() }

  Timer {
    interval: root.interval
    repeat: true
    running: root.active
    onTriggered: root.refresh()
  }

  Process {
    id: proc
    onRunningChanged: if (!running && root.asked !== root.agent && root.active) Qt.callLater(root.refresh)
    command: root.asked ? ["python3", "-I", root.scriptPath, "--live", "--agent", root.asked]
                        : ["python3", "-I", root.scriptPath, "--live"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        if (root.asked !== root.agent) return      // the filter changed meanwhile
        var parsed = null
        try { parsed = JSON.parse(text) } catch (e) { parsed = null }
        if (!parsed || !Array.isArray(parsed.calls)) { root.failed = true; return }
        root.failed = false
        root.generatedAt = Number(parsed.generatedAt) || Date.now()
        // Only hand the page a new list when something changed, so the table
        // isn't rebuilt every two seconds for nothing.
        var calls = parsed.calls.slice(0, 200).map(root.sanitize).filter(function(c) { return c.id !== "" })
        var serialized = JSON.stringify(calls)
        if (serialized !== root.lastText) {
          root.lastText = serialized
          var known = root.known, fresh = {}
          for (var i = 0; i < calls.length; i++) {
            if (!known[calls[i].id]) { if (root.primed) fresh[calls[i].id] = true; known[calls[i].id] = true }
          }
          root.known = known
          root.primed = true
          root.fresh = fresh
          root.calls = calls
        }
      }
    }
  }
}
