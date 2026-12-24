import QtQuick
import Quickshell
import Quickshell.Io

// agent-guard's state and every change to it, shared by the window's pages
// and the popup. Changes go through guard/apply.py; the translation through
// guard/translate.py in the private venv. Text read here comes from the policy
// file and the model's answer: callers draw it as plain text.
Item {
  id: root
  visible: false

  property var status: null        // apply.py status
  property string error: ""
  readonly property bool translating: translateProc.running
  readonly property bool running: actionProc.running
  readonly property bool busy: actionProc.running || keyProc.running || translateProc.running
  property string pendingDescription: ""
  property string pendingKey: ""

  readonly property var policy: status ? status.policy : null
  readonly property var proposal: status ? status.proposed : null
  readonly property bool enabled: !!(status && status.enabled)
  readonly property var rules: policy && Array.isArray(policy.rules) ? policy.rules : []
  readonly property string home: Quickshell.env("HOME")
  // The agents the guard can be in, "claude", "codex" and the others by catalog id: { name, state, canAsk, through, partly, step, note }.
  readonly property var agents: status && status.agents && typeof status.agents === "object" ? status.agents : ({})
  // How rules get drafted: "api" (Anthropic SDK in the private venv), "claude" or "codex".
  readonly property string drafter: status && status.drafter ? status.drafter : "api"
  readonly property bool drafterReady: !!(status && status.drafters && status.drafters[drafter])
  property string translateDrafter: "api"

  signal changed()                 // the live policy changed: refresh what depends on it
  signal translated()              // a description became a proposal
  signal keySaved()

  function path(file) {
    var url = String(Qt.resolvedUrl("guard/" + file))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  function refresh() { if (!statusProc.running) statusProc.running = true }

  function run(args) {
    if (actionProc.running) return
    root.error = ""
    actionProc.command = ["python3", "-I", path("apply.py")].concat(args)
    actionProc.running = true
  }

  function translate(description) {
    if (translateProc.running || description.trim() === "") return
    root.error = ""
    root.translateDrafter = root.drafter
    root.pendingDescription = JSON.stringify({ description: description.trim(), drafter: root.drafter })
    translateProc.running = true
  }

  function saveKey(key) {
    if (keyProc.running) return
    root.error = ""
    root.pendingKey = JSON.stringify({ key: key.trim() })
    keyProc.running = true
  }

  function parse(textOut) {
    try { return JSON.parse(textOut) } catch (e) { return { error: "output" } }
  }

  function showError(result) {
    root.error = result.error === "output" ? "output" : String(result.error).slice(0, 300)
  }

  Component.onCompleted: refresh()

  Process {
    id: statusProc
    command: ["python3", "-I", root.path("apply.py"), "status"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.showError(result)
        else root.status = result
      }
    }
  }

  Process {
    id: actionProc
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.showError(result)
        root.refresh()
        root.changed()
      }
    }
  }

  Process {
    id: translateProc
    // Only the API drafter needs the venv's SDK; the command lines need plain python3.
    command: [root.translateDrafter === "api" ? root.home + "/.local/share/agent-guard/venv/bin/python" : "python3", "-I", root.path("translate.py")]
    stdinEnabled: true
    onRunningChanged: if (running && root.pendingDescription !== "") { write(root.pendingDescription + "\n"); root.pendingDescription = "" }
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.showError(result)
        else root.translated()
        root.refresh()
      }
    }
  }

  Process {
    id: keyProc
    command: ["python3", "-I", root.path("apply.py"), "set-key"]
    stdinEnabled: true
    onRunningChanged: if (running && root.pendingKey !== "") { write(root.pendingKey + "\n"); root.pendingKey = "" }
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.showError(result)
        else root.keySaved()
        root.refresh()
      }
    }
  }
}
