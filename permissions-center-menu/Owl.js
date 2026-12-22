.pragma library

// Shared logic for the popup and the window: grouping guard rules into rows,
// the rows of a proposal, and the sentences that describe a guarded action.
// `strings` is the caller's Translations object.

var OUTCOMES = ["block", "ask", "flag"]

function ruleName(rule) {
  return String(rule.name || rule.reason || rule.pattern || "")
}

// Rules with the same name, access and action become one row:
// [{ name, patterns: [..], ids: [..], access, action }]
function groupRules(rules) {
  var rows = [], byKey = {}
  for (var i = 0; i < (rules || []).length; i++) {
    var r = rules[i]
    if (!r || !r.pattern) continue
    var key = ruleName(r) + "\u0000" + r.access + "\u0000" + r.action
    var row = byKey[key]
    if (!row) {
      row = byKey[key] = { name: ruleName(r), patterns: [], ids: [], indexes: [], access: r.access, action: r.action }
      rows.push(row)
    }
    row.patterns.push(String(r.pattern))
    if (r.id) row.ids.push(String(r.id))
    row.indexes.push(i)
  }
  return rows
}

// The proposal as review rows: ADD / CHANGE rows from its rules, REMOVE rows
// from its remove list. [{ kind, name, patterns, ids, indexes, access, action, oldAction }]
function proposalRows(proposal, policy) {
  if (!proposal) return []
  var live = {}
  var liveRules = policy && policy.rules ? policy.rules : []
  for (var i = 0; i < liveRules.length; i++) live[liveRules[i].pattern] = liveRules[i]
  var rows = groupRules(proposal.rules || []).map(function(row) {
    var old = null
    for (var j = 0; j < row.patterns.length; j++) if (live[row.patterns[j]]) { old = live[row.patterns[j]]; break }
    row.kind = old ? "change" : "add"
    row.oldAction = old && old.action !== row.action ? old.action : ""
    row.oldAccess = old && old.access !== row.access ? old.access : ""
    return row
  })
  groupRules(proposal.remove || []).forEach(function(row) {
    row.kind = "remove"
    row.oldAction = ""
    rows.push(row)
  })
  return rows
}

// Sum of hits over a row's patterns.
function hits(row, ruleHits) {
  var n = 0
  for (var i = 0; i < row.patterns.length; i++) n += Number((ruleHits || {})[row.patterns[i]] || 0)
  return n
}

function agentName(strings, agent) {
  return agent === "claude" ? "Claude Code" : agent === "codex" ? "Codex"
    : !agent || agent === "other" ? strings.t("agent.other") : agent      // another agent the guard is in: its name
}

// Claude Code and Codex keep their own colours; every other agent shares one.
function agentColor(agent, colors) {
  return agent === "codex" ? colors.warning : agent === "claude" ? colors.accent : colors.foreground
}

// The other agents that belong in the main list with Claude Code and Codex:
// those the person chose to govern, even while a step is left or the hook has
// gone (their row says so), and those found here that run Claude Code's hooks.
function governed(agents, found) {
  var ids = {}
  ;(found || []).forEach(function(a) { ids[a.id] = true })
  return Object.keys(agents).filter(function(id) {
    var a = agents[id]
    if (id === "claude" || id === "codex") return false      // always there, governed or not
    return a.through ? a.state === "through" && !a.partly && ids[id] === true : ["on", "waiting", "unfinished", "broken"].indexOf(a.state) !== -1
  }).sort()
}

// "Claude Code tried to read" / "Codex wanted to edit · you allowed it" / "Claude Code read"
function sentence(strings, item) {
  var who = agentName(strings, item.agent)
  var verbKey = "verb." + item.outcome + "." + item.category
  var text = strings.t(verbKey).arg(who)
  if (item.category === "other") text = text.arg(item.tool)    // only these name the tool (%2)
  if (item.outcome === "ask" && (item.resolution === "allowed" || item.resolution === "denied"))
    text += strings.t("verb.answer." + item.resolution)
  return text
}

function outcomeText(strings, item) {
  return strings.t("outcome." + (item.resolution || "unknown"))
}

function explanation(strings, item) {
  var who = agentName(strings, item.agent)
  if (item.outcome === "block") return strings.t("explain.block").arg(who)
  if (item.outcome === "flag") return strings.t("explain.flag")
  var text = strings.t("explain.ask").arg(who)
  if (item.resolution === "allowed" || item.resolution === "denied") text += " " + strings.t("explain.ask." + item.resolution)
  return text
}

function actionLabel(strings, action) {
  return strings.t("guard.action." + action)
}

function categoryList(categories) {
  var list = ["read", "run", "edit", "other"].map(function(k) { return { key: k, count: Number((categories || {})[k] || 0) } })
  return list.sort(function(a, b) { return b.count - a.count })
}

// "just now", "5 min ago", "3 hours ago", "2 days ago". `format` writes the number.
function ago(strings, format, ts, now) {
  if (!ts) return "—"
  var minutes = Math.floor(Math.max(0, now - ts) / 60000)
  if (minutes < 1) return strings.t("agents.ago.now")
  if (minutes < 60) return strings.tn("swarm.ago.min", minutes).arg(format(minutes))
  var hours = Math.floor(minutes / 60)
  if (hours < 48) return strings.tn("swarm.ago.hour", hours).arg(format(hours))
  var days = Math.floor(hours / 24)
  return strings.tn("agents.ago.day", days).arg(format(days))
}

// One harness's instances added up. An instance is a session or a run;
// subagents live inside one, so they are counted apart.
function harness(id, agents) {
  var h = { id: id, running: 0, working: 0, instances: 0, subagents: 0, calls: 0, messages: 0, lastTs: 0 }
  agents.forEach(function(n) {
    if (n.agent !== id) return
    h.calls += n.calls
    h.messages += n.messages
    h.lastTs = Math.max(h.lastTs, n.lastTs)
    if (n.kind === "subagent") { h.subagents++; return }
    h.instances++
    if (n.running) h.running++
    if (n.running && n.active) h.working++
  })
  return h
}

// Most recently active first, each instance followed by the ones it started.
function grouped(agents) {
  var sorted = agents.slice().sort(function(a, b) { return b.lastTs - a.lastTs })
  var ids = {}, kids = {}, out = []
  sorted.forEach(function(n) { ids[n.id] = true })
  sorted.forEach(function(n) { if (n.parent && ids[n.parent]) (kids[n.parent] = kids[n.parent] || []).push(n) })
  function add(n, depth) {
    out.push(Object.assign({ depth: depth }, n))
    ;(kids[n.id] || []).forEach(function(k) { add(k, Math.min(depth + 1, 3)) })
  }
  sorted.forEach(function(n) { if (!(n.parent && ids[n.parent])) add(n, 0) })
  return out
}
