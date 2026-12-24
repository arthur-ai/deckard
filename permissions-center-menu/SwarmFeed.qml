import QtQuick
import Quickshell.Io

// The sessions open now, the agents they started and the messages between them, from
// `collect.py --swarm`, refreshed every few seconds while `active`.
// Labels, descriptions and message text come from the agents' logs, so they
// are bounded and kept to known values here and drawn as plain text.
Item {
  id: root
  visible: false

  property bool active: false
  property int interval: 3000
  property int minutes: 60
  property var nodes: []
  property var edges: []
  property real generatedAt: 0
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

  function node(n) {
    n = n || {}
    return {
      id: text(n.id, 120),
      agent: oneOf(n.agent, ["claude", "codex"], "other"),
      kind: oneOf(n.kind, ["session", "subagent", "run"], "session"),
      label: text(n.label, 80),
      detail: text(n.detail, 160),
      model: text(n.model, 60),
      project: text(n.project, 300),
      parent: text(n.parent, 120),
      firstTs: ms(n.firstTs),
      lastTs: ms(n.lastTs),
      calls: Math.max(0, Math.min(Math.floor(Number(n.calls) || 0), 1e7)),
      active: n.active === true,
      finished: n.finished === true
    }
  }

  function edge(e) {
    e = e || {}
    var events = Array.isArray(e.events) ? e.events.slice(-30) : []
    return {
      from: text(e.from, 120),
      to: text(e.to, 120),
      kind: oneOf(e.kind, ["agent", "run"], "agent"),
      events: events.map(function(v) {
        v = v || {}
        return { ts: ms(v.ts), dir: oneOf(v.dir, ["out", "back"], "out"), text: text(v.text, 160) }
      })
    }
  }

  onActiveChanged: if (active) refresh()
  onMinutesChanged: { lastText = ""; refresh() }

  Timer {
    interval: root.interval
    repeat: true
    running: root.active
    onTriggered: root.refresh()
  }

  Process {
    id: proc
    command: ["python3", "-I", root.scriptPath, "--swarm", "--minutes", String(root.minutes)]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = null
        try { parsed = JSON.parse(text) } catch (e) { parsed = null }
        if (!parsed || !Array.isArray(parsed.nodes) || !Array.isArray(parsed.edges)) { root.failed = true; return }
        root.failed = false
        root.loaded = true
        root.generatedAt = Number(parsed.generatedAt) || Date.now()
        var nodes = parsed.nodes.slice(0, 60).map(root.node).filter(function(n) { return n.id !== "" })
        var ids = {}
        nodes.forEach(function(n) { ids[n.id] = true })
        nodes.forEach(function(n) { if (!ids[n.parent]) n.parent = "" })
        var edges = parsed.edges.slice(0, 200).map(root.edge).filter(function(e) { return ids[e.from] && ids[e.to] })
        // Only hand the page new lists when something changed.
        var serialized = JSON.stringify([nodes, edges])
        if (serialized !== root.lastText) {
          root.lastText = serialized
          root.edges = edges
          root.nodes = nodes
        }
      }
    }
  }
}
