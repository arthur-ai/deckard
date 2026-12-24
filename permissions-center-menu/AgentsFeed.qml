import QtQuick
import Quickshell.Io

// Every agent Deckard has seen in the last `hours`: sessions, subagents and
// runs of one agent by another, from `collect.py --agents`, refreshed every
// few seconds while `active`. Labels and descriptions come from the agents'
// logs, so they are bounded and kept to known values here.
Item {
  id: root
  visible: false

  property bool active: false
  property int interval: 5000
  property int hours: 24
  property var agents: []
  property bool failed: false
  property bool loaded: false
  property string lastText: ""

  readonly property string scriptPath: {
    var url = String(Qt.resolvedUrl("collect.py"))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  function refresh() { if (!proc.running) proc.running = true }
  function text(value, limit) { return typeof value === "string" ? value.slice(0, limit) : "" }
  function oneOf(value, allowed, fallback) { return allowed.indexOf(value) !== -1 ? value : fallback }
  function ms(value) { return Math.max(0, Math.min(Number(value) || 0, 1e15)) }
  function count(value) { return Math.max(0, Math.min(Math.floor(Number(value) || 0), 1e7)) }

  function sanitize(n) {
    n = n || {}
    return {
      id: text(n.id, 120),
      agent: /^[a-z0-9][a-z0-9-]{0,39}$/.test(String(n.agent)) ? String(n.agent) : "other",
      kind: oneOf(n.kind, ["session", "subagent", "run"], "session"),
      label: text(n.label, 80),
      detail: text(n.detail, 160),
      model: text(n.model, 60),
      project: text(n.project, 300),
      parent: text(n.parent, 120),
      firstTs: ms(n.firstTs),
      lastTs: ms(n.lastTs),
      calls: count(n.calls),
      messages: count(n.messages),
      active: n.active === true,
      running: n.running === true,
      finished: n.finished === true
    }
  }

  function find(id) {
    for (var i = 0; i < agents.length; i++) if (agents[i].id === id) return agents[i]
    return null
  }

  onActiveChanged: if (active) refresh()
  onHoursChanged: { lastText = ""; refresh() }

  Timer {
    interval: root.interval
    repeat: true
    running: root.active
    onTriggered: root.refresh()
  }

  Process {
    id: proc
    command: ["python3", "-I", root.scriptPath, "--agents", "--hours", String(root.hours)]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = null
        try { parsed = JSON.parse(text) } catch (e) { parsed = null }
        if (!parsed || !Array.isArray(parsed.agents)) { root.failed = true; return }
        root.failed = false
        root.loaded = true
        var agents = parsed.agents.slice(0, 300).map(root.sanitize).filter(function(n) { return n.id !== "" })
        var serialized = JSON.stringify(agents)
        if (serialized !== root.lastText) {
          root.lastText = serialized
          root.agents = agents
        }
      }
    }
  }
}
