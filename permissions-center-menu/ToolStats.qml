import QtQuick
import Quickshell.Io

// Runs collect.py and holds its validated result. Shared by the bar widget
// and the floating window so both read the logs the same way.
Item {
  id: root
  visible: false

  // { generatedAt, hours, bucketHours, total, guarded: [..], ruleHits: {pattern: n}, builtinHits,
  //   agents: [{ id, name, total, flagged, sessions, busiestHour, categories: {read, run, edit, other},
  //              tools: [{name, count, flagged}], otherTools, hourly: [buckets], flaggedHourly: [buckets], guard, permissions }] }
  // flagged counts are calls agent-guard blocked, asked about or flagged; each is at most its total.
  property var result: null
  property int hours: 24           // 24, or 168 for the last 7 days
  property bool loading: collector.running
  property bool failed: false
  readonly property int total: result ? result.total : 0
  readonly property var agents: result ? result.agents : []
  readonly property var guarded: result ? result.guarded : []
  onHoursChanged: refresh()

  readonly property string scriptPath: {
    var url = String(Qt.resolvedUrl("collect.py"))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  property bool pending: false
  function refresh() {
    if (collector.running) { pending = true; return }
    collector.command = ["python3", "-I", root.scriptPath, "--hours", String(root.hours)]
    collector.running = true
  }

  function count(value, cap) {
    var n = Number(value)
    if (!isFinite(n) || n < 0) return 0
    return Math.min(Math.floor(n), cap || 100000000)
  }

  function text(value, max) {
    return String(value === undefined || value === null ? "" : value).slice(0, max)
  }

  function oneOf(value, allowed, fallback) {
    return allowed.indexOf(value) !== -1 ? value : fallback
  }

  function sanitizeGuard(g) {
    if (!g || typeof g !== "object") return { block: 0, ask: 0, flag: 0 }
    return { block: count(g.block), ask: count(g.ask), flag: count(g.flag) }
  }

  // One guarded action: paths, tools and rule names come from the agents'
  // calls and the policy, so every field is bounded and kept to known values.
  function sanitizeGuarded(e) {
    e = e || {}
    var rule = e.rule && typeof e.rule === "object" ? e.rule : {}
    var outcome = oneOf(e.outcome, ["block", "ask", "flag"], "")
    if (!outcome) return null
    return {
      id: /^[0-9]{10,16}-[0-9a-z]{1,12}$/.test(String(e.id)) ? String(e.id) : "",
      ts: count(e.ts, 1e15),
      agent: oneOf(e.agent, ["claude", "codex"], "other"),
      tool: text(e.tool, 80),
      category: oneOf(e.category, ["read", "run", "edit", "other"], "other"),
      outcome: outcome,
      target: text(e.target, 300),
      rule: { name: text(rule.name, 80), pattern: text(rule.pattern, 300),
              action: oneOf(rule.action, ["block", "ask", "flag"], outcome), builtin: rule.builtin === true },
      resolution: oneOf(e.resolution, ["stopped", "wentAhead", "allowed", "denied", "pending", "unknown"], "unknown")
    }
  }

  // Settings and rules come from config files, some written by other people
  // (a repo's .claude/settings.json): only known keys and bounded strings pass.
  function sanitizePermissions(p) {
    if (!p || typeof p !== "object") return null
    var settingKeys = ["mode", "sandbox", "approval", "network", "profile", "bypassDisabled"]
    var decisions = ["allow", "ask", "deny"]
    var settings = [], rules = [], projects = []
    var src = Array.isArray(p.settings) ? p.settings : []
    for (var i = 0; i < Math.min(src.length, 10); i++) {
      var s = src[i] || {}
      if (settingKeys.indexOf(s.key) === -1) continue
      settings.push({ key: s.key, value: s.value === null || s.value === undefined ? "" : text(s.value, 80) })
    }
    src = Array.isArray(p.rules) ? p.rules : []
    for (i = 0; i < Math.min(src.length, 300); i++) {
      var r = src[i] || {}
      if (decisions.indexOf(r.decision) === -1) continue
      rules.push({ decision: r.decision, rule: text(r.rule, 200), scope: text(r.scope, 200) })
    }
    src = Array.isArray(p.projects) ? p.projects : []
    for (i = 0; i < Math.min(src.length, 100); i++) {
      var pr = src[i] || {}
      projects.push({ path: text(pr.path, 200), value: text(pr.value, 40) })
    }
    return {
      file: text(p.file, 300),
      settings: settings,
      rules: rules,
      projects: projects,
      projectKey: p.projectKey === "trust" ? "trust" : "mode",
      hooks: count(p.hooks, 1000)
    }
  }

  // The script is ours, but its output carries tool names from agent logs:
  // keep shapes and sizes bounded before anything binds to them.
  function sanitize(raw) {
    var parsed = JSON.parse(raw)
    if (!parsed || !Array.isArray(parsed.agents)) throw new Error("bad shape")
    var agents = []
    var total = 0
    var hours = parsed.hours === 168 ? 168 : 24
    var bucketHours = hours === 168 ? 6 : 1
    var buckets = hours / bucketHours
    for (var i = 0; i < Math.min(parsed.agents.length, 16); i++) {
      var a = parsed.agents[i] || {}
      var tools = []
      var src = Array.isArray(a.tools) ? a.tools : []
      for (var j = 0; j < Math.min(src.length, 40); j++) {
        var n = count(src[j] && src[j].count)
        tools.push({ name: text(src[j] && src[j].name, 80), count: n, flagged: Math.min(count(src[j] && src[j].flagged), n) })
      }
      var hourly = [], flaggedHourly = []
      for (var h = 0; h < buckets; h++) {
        hourly.push(Array.isArray(a.hourly) ? count(a.hourly[h]) : 0)
        flaggedHourly.push(Math.min(Array.isArray(a.flaggedHourly) ? count(a.flaggedHourly[h]) : 0, hourly[h]))
      }
      var agent = {
        guard: sanitizeGuard(a.guard),
        permissions: sanitizePermissions(a.permissions),
        id: text(a.id, 32),
        name: text(a.name, 40),
        total: count(a.total),
        flagged: Math.min(count(a.flagged), count(a.total)),
        sessions: count(a.sessions, 100000),
        busiestHour: a.busiestHour === null || a.busiestHour === undefined ? -1 : Math.min(count(a.busiestHour), 23),
        categories: { read: count(a.categories && a.categories.read), run: count(a.categories && a.categories.run),
                      edit: count(a.categories && a.categories.edit), other: count(a.categories && a.categories.other) },
        tools: tools,
        otherTools: count(a.otherTools),
        hourly: hourly,
        flaggedHourly: flaggedHourly
      }
      total += agent.total
      agents.push(agent)
    }
    var guarded = []
    var gsrc = Array.isArray(parsed.guarded) ? parsed.guarded : []
    for (var g = 0; g < Math.min(gsrc.length, 200); g++) {
      var item = sanitizeGuarded(gsrc[g])
      if (item) guarded.push(item)
    }
    var ruleHits = {}
    if (parsed.ruleHits && typeof parsed.ruleHits === "object") {
      var keys = Object.keys(parsed.ruleHits).slice(0, 500)
      for (var k = 0; k < keys.length; k++) ruleHits[text(keys[k], 300)] = count(parsed.ruleHits[keys[k]])
    }
    return { generatedAt: count(parsed.generatedAt, 1e15), hours: hours, bucketHours: bucketHours, total: total,
             agents: agents, guarded: guarded, ruleHits: ruleHits, builtinHits: count(parsed.builtinHits) }
  }

  Process {
    id: collector
    running: false
    command: ["python3", "-I", root.scriptPath, "--hours", "24"]
    onRunningChanged: if (!running && root.pending) { root.pending = false; root.refresh() }
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        try {
          root.result = root.sanitize(text)
          root.failed = false
        } catch (e) {
          console.warn("thomas.tool-calls: could not read collector output:", e)
          root.failed = true
        }
      }
    }
    stderr: StdioCollector {
      waitForEnd: true
      onStreamFinished: if (text.length > 0) console.warn("thomas.tool-calls:", text.slice(0, 500))
    }
  }
}
