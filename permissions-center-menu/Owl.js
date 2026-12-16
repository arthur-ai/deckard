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
  return agent === "claude" ? "Claude Code" : agent === "codex" ? "Codex" : strings.t("agent.other")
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
