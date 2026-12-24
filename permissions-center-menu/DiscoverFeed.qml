import QtQuick
import Quickshell.Io

// Agents installed on this machine beyond the ones Deckard watches, from
// `discover.py` (ai-detection-spec). It scans only when asked; the last scan's
// result is read from disk the first time the page opens. Names and paths come
// from the machine, so they are bounded here.
Item {
  id: root
  visible: false

  property bool active: false
  property var result: null         // { scannedAt, specVersion, known, agents, gaps }
  property string error: ""         // osquery | download | scan
  property bool asked: false        // the saved result was read
  readonly property bool scanning: proc.running && !proc.saved

  readonly property string scriptPath: {
    var url = String(Qt.resolvedUrl("discover.py"))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  function scan() { start(false) }
  function start(saved) {
    if (proc.running) return
    proc.saved = saved
    proc.running = true
  }
  onActiveChanged: if (active && !asked) { asked = true; start(true) }

  function text(value, limit) { return typeof value === "string" ? value.slice(0, limit) : "" }
  function list(value, limit) { return Array.isArray(value) ? value.slice(0, limit) : [] }

  function sanitize(a) {
    a = a || {}
    return {
      id: text(a.id, 80), name: text(a.name, 80), type: text(a.type, 60), version: text(a.version, 40),
      running: a.running === true, traceOnly: a.traceOnly === true, isNew: a.new === true,
      evidence: list(a.evidence, 12).map(function(e) {
        e = e || {}
        return { route: text(e.route, 40), id: text(e.id, 400), path: text(e.path, 400) }
      })
    }
  }

  Process {
    id: proc
    property bool saved: false
    command: ["python3", "-I", root.scriptPath].concat(saved ? ["--last"] : [])
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = null
        try { parsed = JSON.parse(text) } catch (e) { parsed = null }
        if (!parsed || !Array.isArray(parsed.agents)) {
          if (!proc.saved) root.error = parsed && ["osquery", "download"].indexOf(parsed.error) !== -1 ? parsed.error : "scan"
          return
        }
        if (!proc.saved) root.error = ""
        root.result = {
          scannedAt: Math.max(0, Math.min(Number(parsed.scannedAt) || 0, 1e15)),
          specVersion: root.text(parsed.specVersion, 20),
          known: Math.max(0, Math.min(Math.floor(Number(parsed.known) || 0), 1e5)),
          agents: root.list(parsed.agents, 200).map(root.sanitize).filter(function(a) { return a.id !== "" }),
          gaps: root.list(parsed.gaps, 30).map(function(g) { return { source: root.text((g || {}).source, 40), reason: root.text((g || {}).reason, 60) } })
        }
      }
    }
  }
}
