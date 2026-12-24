import Foundation

// What collect.py reports, after the same checks the Omarchy plugin's
// ToolStats.qml makes: tool names, paths and rules come from agent logs and
// config files other people wrote, so every list and string is bounded and
// every count clamped before the UI binds to it.

public struct ToolCount: Equatable {
    public let name: String
    public let count: Int
    /// Calls agent-guard blocked, asked about or flagged; at most `count`.
    public let flagged: Int
}

public struct GuardEvent: Equatable {
    public let ts: Int64          // milliseconds since 1970
    public let tool: String
    public let outcome: String    // block | ask | flag
    public let target: String
    public let rule: String
}

public struct GuardActivity: Equatable {
    public let block: Int
    public let ask: Int
    public let flag: Int
    public let recent: [GuardEvent]
    public var total: Int { block + ask + flag }

    public static let empty = GuardActivity(block: 0, ask: 0, flag: 0, recent: [])
}

public struct PermissionSetting: Equatable {
    public let key: String        // mode | sandbox | approval | network | profile | bypassDisabled
    public let value: String      // "" = not set, the agent's default applies
}

public struct PermissionRule: Equatable {
    public let decision: String   // allow | ask | deny
    public let rule: String
    public let scope: String      // user | managed | a project path
}

public struct ProjectSetting: Equatable {
    public let path: String
    public let value: String
}

public struct Permissions: Equatable {
    /// The agent's own settings file, ~-abbreviated.
    public let file: String
    public let settings: [PermissionSetting]
    public let rules: [PermissionRule]
    public let projects: [ProjectSetting]
    public let projectKey: String // trust (Codex) | mode (Claude Code)
    public let hooks: Int
}

/// Calls per kind of action: read | run | edit | other.
public struct Categories: Equatable {
    public let read: Int
    public let run: Int
    public let edit: Int
    public let other: Int
    public var total: Int { read + run + edit + other }

    public static let empty = Categories(read: 0, run: 0, edit: 0, other: 0)

    public init(read: Int, run: Int, edit: Int, other: Int) {
        self.read = read
        self.run = run
        self.edit = edit
        self.other = other
    }

    /// Largest first; ties keep the order read, run, edit, other.
    public var ordered: [CategoryCount] {
        let all = [
            CategoryCount(key: "read", label: "Read", count: read),
            CategoryCount(key: "run", label: "Run", count: run),
            CategoryCount(key: "edit", label: "Edit", count: edit),
            CategoryCount(key: "other", label: "Other", count: other),
        ]
        return all.enumerated()
            .sorted { $0.element.count != $1.element.count ? $0.element.count > $1.element.count : $0.offset < $1.offset }
            .map(\.element)
    }
}

public struct CategoryCount: Equatable {
    public let key: String
    public let label: String
    public let count: Int
}

public struct AgentStats: Equatable {
    public let id: String
    public let name: String
    public let total: Int
    public let flagged: Int
    public let sessions: Int
    /// The local hour of the day (0-23) with the most calls; nil without calls.
    public let busiestHour: Int?
    public let categories: Categories
    public let tools: [ToolCount]
    public let otherTools: Int
    /// One count per bucket (Stats.buckets of them), oldest first.
    public let hourly: [Int]
    /// The flagged share of each bucket; each at most that bucket's count.
    public let flaggedHourly: [Int]
    public let guardActivity: GuardActivity
    public let permissions: Permissions?
}

/// One action agent-guard blocked, asked about or flagged.
public struct GuardedRuleRef: Equatable {
    public let name: String
    public let pattern: String
    public let action: String     // block | ask | flag
    public let builtin: Bool

    /// The rule's name, else its pattern.
    public var displayName: String { name.isEmpty ? pattern : name }
}

public struct GuardedItem: Equatable, Identifiable {
    public let id: String
    public let ts: Int64          // milliseconds since 1970
    public let agent: String      // claude | codex | other
    public let tool: String
    public let category: String   // read | run | edit | other
    public let outcome: String    // block | ask | flag
    public let target: String
    public let rule: GuardedRuleRef
    /// stopped | wentAhead | allowed | denied | pending | unknown
    public let resolution: String
}

public struct AxisLabel: Equatable {
    public let index: Int
    public let text: String
}

public struct Stats: Equatable {
    public let generatedAt: Int64 // milliseconds since 1970
    public let hours: Int         // 24 | 168
    public let bucketHours: Int   // 1 | 6
    public let total: Int
    public let agents: [AgentStats]
    /// Newest first.
    public let guarded: [GuardedItem]
    /// Guard hits per rule pattern in the window.
    public let ruleHits: [String: Int]
    /// Hits on the guard's own always-on rules.
    public let builtinHits: Int

    /// How many buckets each agent's hourly list has.
    public var buckets: Int { max(1, hours / max(1, bucketHours)) }

    /// The start of the window, in milliseconds since 1970.
    public var windowStart: Int64 { generatedAt - Int64(hours) * 3_600_000 }

    /// The start of bucket `index`, in milliseconds since 1970.
    public func bucketStart(_ index: Int) -> Int64 {
        generatedAt - Int64(buckets - index) * Int64(bucketHours) * 3_600_000
    }

    /// Guarded items newer than `hours` hours before generatedAt.
    public func recentGuarded(hours: Int) -> [GuardedItem] {
        let since = generatedAt - Int64(hours) * 3_600_000
        return guarded.filter { $0.ts >= since }
    }

    /// Each bucket's guarded calls over all agents.
    public var flaggedPerBucket: [Int] {
        (0..<buckets).map { i in agents.reduce(0) { $0 + (i < $1.flaggedHourly.count ? $1.flaggedHourly[i] : 0) } }
    }

    /// Each bucket's calls over all agents.
    public var totalPerBucket: [Int] {
        (0..<buckets).map { i in agents.reduce(0) { $0 + (i < $1.hourly.count ? $1.hourly[i] : 0) } }
    }

    /// X-axis labels for the activity chart: every third hour for a day,
    /// the weekday where each day starts for a week.
    public func axisLabels(timeZone: TimeZone = .current) -> [AxisLabel] {
        var labels: [AxisLabel] = []
        for i in 0..<buckets {
            let start = bucketStart(i)
            if hours <= 24 {
                if i % 3 == 0 {
                    labels.append(AxisLabel(index: i, text: Fmt.pattern("HH", ms: start, timeZone: timeZone) + ":00"))
                }
            } else if i > 0 && !Fmt.sameDay(start, bucketStart(i - 1), timeZone: timeZone) {
                labels.append(AxisLabel(index: i, text: Fmt.pattern("EEE", ms: start, timeZone: timeZone)))
            }
        }
        return labels
    }

    /// Guard hits over a group of patterns.
    public func hits(_ patterns: [String]) -> Int {
        patterns.reduce(0) { $0 + (ruleHits[$1] ?? 0) }
    }
}

public enum ParseError: Error {
    case badShape
}

/// One tool call in the live table, from `collect.py --live`. Everything in it
/// comes from an agent's log, so it is bounded and kept to known values.
public struct LiveCall: Equatable, Identifiable {
    public let id: String
    public let ts: Int64              // milliseconds since 1970
    public let agent: String          // claude | codex | other
    public let tool: String
    public let category: String       // read | run | edit | other
    public let text: String
    public let project: String
    public let status: String         // running | done | failed | blocked | allowed | unknown
    public let guardOutcome: String?  // block | ask | flag
    public let guardEvent: String     // the guard event's id, for its detail page
    public let guardRule: String
    public var agentName: String = "" // another agent's name; "" for Claude Code and Codex
    public var agentId: String = ""   // the agent that made it, as `--agents` names it

    /// "mcp__ccd_turn__update_plan" reads as "update_plan".
    public var shortTool: String {
        guard tool.hasPrefix("mcp__") else { return tool }
        return tool.components(separatedBy: "__").last.flatMap { $0.isEmpty ? nil : $0 } ?? tool
    }

    /// The project's own folder name.
    public var projectName: String {
        let trimmed = project.hasSuffix("/") ? String(project.dropLast()) : project
        return trimmed.components(separatedBy: "/").last.flatMap { $0.isEmpty ? nil : $0 } ?? project
    }

    public static func parseList(_ object: [String: Any]) -> [LiveCall] {
        Clean.list(object["calls"], max: 200).compactMap { c in
            let id = Clean.text(c["id"], max: 80)
            guard !id.isEmpty else { return nil }
            let g = c["guard"] as? [String: Any]
            let outcome = Clean.outcome(g?["outcome"])
            let event = Clean.text(g?["event"], max: 40)
            let agent = Clean.agent(c["agent"])
            let category = Clean.text(c["category"], max: 10)
            let status = Clean.text(c["status"], max: 10)
            var call = LiveCall(
                id: id, ts: Clean.ms(c["ts"]),
                agent: agent,
                tool: Clean.text(c["tool"], max: 80),
                category: ["read", "run", "edit", "other"].contains(category) ? category : "other",
                text: Clean.text(c["text"], max: 300),
                project: Clean.text(c["project"], max: 300),
                status: ["running", "done", "failed", "blocked", "allowed", "unknown"].contains(status) ? status : "unknown",
                guardOutcome: outcome,
                guardEvent: event.range(of: "^[0-9]{10,16}-[0-9a-z]{1,12}$", options: .regularExpression) != nil ? event : "",
                guardRule: Clean.text(g?["rule"], max: 80))
            call.agentName = Clean.text(c["agentName"], max: 80)
            call.agentId = Clean.text(c["agentId"], max: 120)
            return call
        }
    }
}

enum Clean {
    /// "claude", "codex" or another agent's catalog id; anything else is "other".
    static func agent(_ value: Any?) -> String {
        let id = text(value, max: 41)
        return id.range(of: "^[a-z0-9][a-z0-9-]{0,39}$", options: .regularExpression) != nil ? id : "other"
    }

    /// A non-negative whole number, like ToolStats.qml's count().
    static func count(_ value: Any?, cap: Double = 100_000_000) -> Int {
        let number: Double
        if let n = value as? NSNumber {
            number = n.doubleValue
        } else if let s = value as? String, let d = Double(s) {
            number = d
        } else {
            return 0
        }
        guard number.isFinite, number >= 0 else { return 0 }
        return Int(min(number.rounded(.down), cap))
    }

    /// A string cut to `max` characters; missing values are "".
    static func text(_ value: Any?, max: Int) -> String {
        guard let value = value, !(value is NSNull) else { return "" }
        let string = (value as? String) ?? "\(value)"
        return String(string.prefix(max))
    }

    static func list(_ value: Any?, max: Int) -> [[String: Any]] {
        guard let items = value as? [Any] else { return [] }
        return items.prefix(max).map { ($0 as? [String: Any]) ?? [:] }
    }
}

extension Clean {
    static func outcome(_ value: Any?) -> String? {
        let outcome = text(value, max: 10)
        return ["block", "ask", "flag"].contains(outcome) ? outcome : nil
    }

    static func ms(_ value: Any?) -> Int64 {
        Int64(count(value, cap: 1e15))
    }

    /// A list of counts padded or cut to `length`.
    static func counts(_ value: Any?, length: Int) -> [Int] {
        let raw = (value as? [Any]) ?? []
        return (0..<length).map { $0 < raw.count ? count(raw[$0]) : 0 }
    }
}

extension Stats {
    /// Parse collect.py's output. Throws when it isn't the expected shape.
    public static func parse(_ data: Data) throws -> Stats {
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rawAgents = root["agents"] as? [Any]
        else { throw ParseError.badShape }

        let hours = Clean.count(root["hours"]) == 168 ? 168 : 24
        let rawBucket = Clean.count(root["bucketHours"])
        let bucketHours = rawBucket >= 1 && rawBucket <= 24 && hours % rawBucket == 0 ? rawBucket : (hours == 168 ? 6 : 1)
        let buckets = hours / bucketHours

        var agents: [AgentStats] = []
        var total = 0
        for item in rawAgents.prefix(16) {
            let a = (item as? [String: Any]) ?? [:]
            let agent = parseAgent(a, buckets: buckets)
            agents.append(agent)
            total += agent.total
        }

        var guarded: [GuardedItem] = []
        for g in Clean.list(root["guarded"], max: 200) {
            if let item = GuardedItem.parse(g) { guarded.append(item) }
        }

        var ruleHits: [String: Int] = [:]
        if let hits = root["ruleHits"] as? [String: Any] {
            for (pattern, n) in hits.prefix(500) {
                ruleHits[String(pattern.prefix(300))] = Clean.count(n)
            }
        }

        return Stats(generatedAt: Clean.ms(root["generatedAt"]), hours: hours, bucketHours: bucketHours,
                     total: total, agents: agents, guarded: guarded, ruleHits: ruleHits,
                     builtinHits: Clean.count(root["builtinHits"]))
    }

    static func parseAgent(_ a: [String: Any], buckets: Int) -> AgentStats {
        let tools = Clean.list(a["tools"], max: 40).map { t -> ToolCount in
            let n = Clean.count(t["count"])
            return ToolCount(name: Clean.text(t["name"], max: 80), count: n,
                             flagged: min(Clean.count(t["flagged"]), n))
        }
        let hourly = Clean.counts(a["hourly"], length: buckets)
        let flaggedRaw = Clean.counts(a["flaggedHourly"], length: buckets)
        let flaggedHourly = zip(flaggedRaw, hourly).map { min($0, $1) }
        let c = (a["categories"] as? [String: Any]) ?? [:]
        let categories = Categories(read: Clean.count(c["read"]), run: Clean.count(c["run"]),
                                    edit: Clean.count(c["edit"]), other: Clean.count(c["other"]))
        var busiest: Int?
        if let n = a["busiestHour"] as? NSNumber, n.doubleValue >= 0, n.doubleValue < 24 {
            busiest = Int(n.doubleValue)
        }
        let agentTotal = Clean.count(a["total"])
        return AgentStats(
            id: Clean.text(a["id"], max: 32),
            name: Clean.text(a["name"], max: 40),
            total: agentTotal,
            flagged: min(Clean.count(a["flagged"]), agentTotal),
            sessions: Clean.count(a["sessions"], cap: 100_000),
            busiestHour: busiest,
            categories: categories,
            tools: tools,
            otherTools: Clean.count(a["otherTools"]),
            hourly: hourly,
            flaggedHourly: flaggedHourly,
            guardActivity: parseGuardActivity(a["guard"]),
            permissions: parsePermissions(a["permissions"])
        )
    }

    static func parseGuardActivity(_ value: Any?) -> GuardActivity {
        guard let g = value as? [String: Any] else { return .empty }
        var recent: [GuardEvent] = []
        for e in Clean.list(g["recent"], max: 20) {
            guard let outcome = Clean.outcome(e["outcome"]) else { continue }
            recent.append(GuardEvent(ts: Clean.ms(e["ts"]), tool: Clean.text(e["tool"], max: 80),
                                     outcome: outcome, target: Clean.text(e["target"], max: 200),
                                     rule: Clean.text(e["rule"], max: 200)))
        }
        return GuardActivity(block: Clean.count(g["block"]), ask: Clean.count(g["ask"]),
                             flag: Clean.count(g["flag"]), recent: recent)
    }

    static func parsePermissions(_ value: Any?) -> Permissions? {
        guard let p = value as? [String: Any] else { return nil }
        let settingKeys = ["mode", "sandbox", "approval", "network", "profile", "bypassDisabled"]
        var settings: [PermissionSetting] = []
        for s in Clean.list(p["settings"], max: 10) {
            let key = Clean.text(s["key"], max: 20)
            guard settingKeys.contains(key) else { continue }
            settings.append(PermissionSetting(key: key, value: Clean.text(s["value"], max: 80)))
        }
        var rules: [PermissionRule] = []
        for r in Clean.list(p["rules"], max: 300) {
            let decision = Clean.text(r["decision"], max: 10)
            guard ["allow", "ask", "deny"].contains(decision) else { continue }
            rules.append(PermissionRule(decision: decision, rule: Clean.text(r["rule"], max: 200),
                                        scope: Clean.text(r["scope"], max: 200)))
        }
        let projects = Clean.list(p["projects"], max: 100).map {
            ProjectSetting(path: Clean.text($0["path"], max: 200), value: Clean.text($0["value"], max: 40))
        }
        return Permissions(file: Clean.text(p["file"], max: 300), settings: settings, rules: rules, projects: projects,
                           projectKey: (p["projectKey"] as? String) == "trust" ? "trust" : "mode",
                           hooks: Clean.count(p["hooks"], cap: 1000))
    }
}

extension GuardedItem {
    /// One `guarded` entry; nil when its outcome isn't one the guard makes.
    static func parse(_ g: [String: Any]) -> GuardedItem? {
        guard let outcome = Clean.outcome(g["outcome"]) else { return nil }
        let r = (g["rule"] as? [String: Any]) ?? [:]
        let agent = Clean.text(g["agent"], max: 40)
        let category = Clean.text(g["category"], max: 10)
        let resolutions = ["stopped", "wentAhead", "allowed", "denied", "pending", "unknown"]
        let resolution = Clean.text(g["resolution"], max: 12)
        return GuardedItem(
            id: Clean.text(g["id"], max: 40),
            ts: Clean.ms(g["ts"]),
            agent: agent.isEmpty ? "other" : agent,
            tool: Clean.text(g["tool"], max: 80),
            category: ["read", "run", "edit"].contains(category) ? category : "other",
            outcome: outcome,
            target: Clean.text(g["target"], max: 300),
            rule: GuardedRuleRef(name: Clean.text(r["name"], max: 200), pattern: Clean.text(r["pattern"], max: 300),
                                 action: Clean.outcome(r["action"]) ?? outcome,
                                 builtin: (r["builtin"] as? Bool) ?? false),
            resolution: resolutions.contains(resolution) ? resolution : "unknown")
    }
}

// ------------------------------------------------------------------ one action's detail

public struct SessionInfo: Equatable {
    public let started: Int64?    // milliseconds since 1970
    public let actions: Int
}

/// A tool call or assistant message near the guarded call in its session log.
public struct AroundEntry: Equatable {
    public let ts: Int64?
    public let kind: String       // tool | message
    public let name: String
    public let text: String
    public let current: Bool
}

/// `collect.py --event <id>`.
public struct EventDetail: Equatable {
    public let event: GuardedItem
    /// The tool input as pretty JSON; "" when the guard didn't log it.
    public let input: String
    public let cwd: String
    public let mode: String
    public let session: SessionInfo?
    public let around: [AroundEntry]
    /// The session log, ~-abbreviated; "" when it wasn't found.
    public let log: String
    /// Its absolute path, for opening it; "" when it wasn't found.
    public let logPath: String

    /// Throws on output that isn't the expected shape; an {"error"} object
    /// becomes DetailError.message.
    public static func parse(_ object: [String: Any]) throws -> EventDetail {
        if let error = object["error"], !(error is NSNull) {
            throw DetailError.message(Clean.text(error, max: 300))
        }
        guard let rawEvent = object["event"] as? [String: Any], let event = GuardedItem.parse(rawEvent)
        else { throw ParseError.badShape }
        var session: SessionInfo?
        if let s = object["session"] as? [String: Any] {
            let started = Clean.ms(s["started"])
            session = SessionInfo(started: started > 0 ? started : nil, actions: Clean.count(s["actions"]))
        }
        let around = Clean.list(object["around"], max: 20).map { e -> AroundEntry in
            let ts = Clean.ms(e["ts"])
            return AroundEntry(ts: ts > 0 ? ts : nil,
                               kind: Clean.text(e["kind"], max: 10) == "message" ? "message" : "tool",
                               name: Clean.text(e["name"], max: 80),
                               text: Clean.text(e["text"], max: 400),
                               current: (e["current"] as? Bool) ?? false)
        }
        let logPath = Clean.text(object["logPath"], max: 1000)
        return EventDetail(event: event, input: Clean.text(object["input"], max: 8000),
                           cwd: Clean.text(object["cwd"], max: 300), mode: Clean.text(object["mode"], max: 80),
                           session: session, around: around, log: Clean.text(object["log"], max: 400),
                           logPath: logPath.hasPrefix("/") ? logPath : "")
    }
}

public enum DetailError: Error, Equatable {
    case message(String)
}

// ------------------------------------------------------------------ guard

/// One agent-guard rule, from the live policy or a proposal.
public struct GuardRule: Equatable {
    public let id: String
    public let pattern: String
    public let access: String     // any | write
    public let action: String     // block | ask | flag
    public let reason: String
    /// A short name ("SSH keys"); older rules have none.
    public let name: String

    public init(id: String, pattern: String, access: String, action: String, reason: String, name: String = "") {
        self.id = id
        self.pattern = pattern
        self.access = access
        self.action = action
        self.reason = reason
        self.name = name
    }

    /// Its name, else its reason, else its pattern.
    public var displayName: String {
        if !name.isEmpty { return name }
        if !reason.isEmpty { return reason }
        return pattern
    }
}

public struct GuardPolicy: Equatable {
    public let rules: [GuardRule]
}

public struct GuardProposal: Equatable {
    public let summary: String
    public let rules: [GuardRule]
    /// Live rules this proposal takes away.
    public let removals: [GuardRule]
    public let notes: [String]
}

/// A set of rules on the Govern page that one click puts in the review.
public struct PremadePolicy: Equatable, Identifiable {
    public let id: String
    public let title: String
    public let description: String
    /// none | partial | added | staged (some of it waits in the review).
    public let state: String
    public let rules: [GuardRule]

    public var actions: [String] {
        rules.reduce(into: [String]()) { if !$0.contains($1.action) { $0.append($1.action) } }
    }

    static func parseList(_ value: Any?) -> [PremadePolicy] {
        Clean.list(value, max: 40).compactMap { p in
            let id = Clean.text(p["id"], max: 40)
            guard id.range(of: "^[a-z0-9-]+$", options: .regularExpression) != nil else { return nil }
            let state = Clean.text(p["state"], max: 10)
            return PremadePolicy(id: id, title: Clean.text(p["title"], max: 80),
                                 description: Clean.text(p["description"], max: 200),
                                 state: ["partial", "added", "staged"].contains(state) ? state : "none",
                                 rules: GuardStatus.rules(p["rules"]))
        }
    }
}

/// `apply.py status`.
public struct GuardStatus: Equatable {
    public let enabled: Bool
    public let policy: GuardPolicy?
    public let proposal: GuardProposal?
    public let hookClaude: Bool
    public let hookCodex: Bool
    public let codexInstalled: Bool
    public let hasKey: Bool
    public let venvReady: Bool
    /// How rules get drafted: "api", "claude" or "codex".
    public let drafter: String
    /// Which drafters can work here.
    public let drafters: [String: Bool]
    /// The pre-made policies and how much of each is in force.
    public var policies: [PremadePolicy] = []
    /// The agents the guard can be in: "claude", "codex" and the others by catalog id.
    public var agents: [String: GovernedAgent] = [:]

    public static let drafterNames = ["api", "claude", "codex"]

    public var drafterReady: Bool { drafters[drafter] ?? false }

    public static func parse(_ object: [String: Any]) -> GuardStatus {
        let hooks = (object["hooks"] as? [String: Any]) ?? [:]
        var policy: GuardPolicy?
        if let p = object["policy"] as? [String: Any] {
            policy = GuardPolicy(rules: rules(p["rules"]))
        }
        var proposal: GuardProposal?
        if let p = object["proposed"] as? [String: Any] {
            proposal = GuardProposal(summary: Clean.text(p["summary"], max: 400), rules: rules(p["rules"]),
                                     removals: rules(p["remove"]),
                                     notes: ((p["notes"] as? [Any]) ?? []).prefix(20).map { Clean.text($0, max: 400) })
        }
        var status = GuardStatus(enabled: (object["enabled"] as? Bool) ?? false, policy: policy, proposal: proposal,
                           hookClaude: (hooks["claude"] as? Bool) ?? false, hookCodex: (hooks["codex"] as? Bool) ?? false,
                           codexInstalled: (object["codexInstalled"] as? Bool) ?? false,
                           hasKey: (object["hasKey"] as? Bool) ?? false,
                           venvReady: (object["venvReady"] as? Bool) ?? false,
                           drafter: drafterNames.contains(object["drafter"] as? String ?? "") ? object["drafter"] as! String : "api",
                           drafters: Dictionary(uniqueKeysWithValues: drafterNames.map { name in
                               (name, ((object["drafters"] as? [String: Any])?[name] as? Bool) ?? false)
                           }))
        status.policies = PremadePolicy.parseList(object["policies"])
        status.agents = GovernedAgent.parse(object["agents"])
        return status
    }

    static func rules(_ value: Any?) -> [GuardRule] {
        Clean.list(value, max: 500).map { r in
            let access = Clean.text(r["access"], max: 10)
            return GuardRule(id: Clean.text(r["id"], max: 40), pattern: Clean.text(r["pattern"], max: 300),
                             access: access == "write" ? "write" : "any",
                             action: Clean.outcome(r["action"]) ?? "block",
                             reason: Clean.text(r["reason"], max: 200),
                             name: Clean.text(r["name"], max: 120))
        }
    }
}

// ------------------------------------------------------------------ rule rows

/// Rules with the same name, access and action, shown as one row.
public struct RuleRow: Equatable {
    public let name: String
    public let access: String     // any | write
    public let action: String     // block | ask | flag
    public let ids: [String]
    public let patterns: [String]

    public var pathsText: String { patterns.joined(separator: " · ") }
    public var writeOnly: Bool { access == "write" }
}

public struct ProposalRow: Equatable {
    public enum Kind: String, Equatable {
        case add, change, remove
    }

    public let kind: Kind
    public let name: String
    public let access: String
    /// The proposed action; for a removal, the live rule's action.
    public let action: String
    /// The live action this row changes, when it differs; nil otherwise.
    public let oldAction: String?
    /// Proposed rule ids (add and change rows).
    public let ids: [String]
    /// Indexes into the proposal's remove list (remove rows).
    public let removeIndexes: [Int]
    public let patterns: [String]

    public var pathsText: String { patterns.joined(separator: " · ") }
}

public enum RuleRows {
    /// Group rules by (display name, access, action), in first-appearance order.
    public static func group(_ rules: [GuardRule]) -> [RuleRow] {
        groupIndexed(rules).map { group -> RuleRow in
            let first = rules[group[0]]
            return RuleRow(name: first.displayName, access: first.access, action: first.action,
                           ids: group.map { rules[$0].id }, patterns: group.map { rules[$0].pattern })
        }
    }

    /// The groups as lists of indexes into `rules`.
    static func groupIndexed(_ rules: [GuardRule]) -> [[Int]] {
        var order: [String] = []
        var groups: [String: [Int]] = [:]
        for (i, rule) in rules.enumerated() {
            let key = rule.displayName + "\u{1F}" + rule.access + "\u{1F}" + rule.action
            if groups[key] == nil {
                order.append(key)
                groups[key] = []
            }
            groups[key]?.append(i)
        }
        return order.compactMap { groups[$0] }
    }

    /// The review rows of a proposal against the live rules: ADD when none of
    /// a group's patterns has a live rule, else CHANGE; then the removals.
    public static func proposal(_ proposal: GuardProposal, live: [GuardRule]) -> [ProposalRow] {
        var liveAction: [String: String] = [:]
        for rule in live where liveAction[rule.pattern] == nil {
            liveAction[rule.pattern] = rule.action
        }
        var rows: [ProposalRow] = []
        for group in groupIndexed(proposal.rules) {
            let rules = group.map { proposal.rules[$0] }
            let first = rules[0]
            let existing = rules.compactMap { liveAction[$0.pattern] }
            let old = existing.first { $0 != first.action }
            rows.append(ProposalRow(kind: existing.isEmpty ? .add : .change, name: first.displayName,
                                    access: first.access, action: first.action, oldAction: old,
                                    ids: rules.map(\.id), removeIndexes: [], patterns: rules.map(\.pattern)))
        }
        for group in groupIndexed(proposal.removals) {
            let first = proposal.removals[group[0]]
            rows.append(ProposalRow(kind: .remove, name: first.displayName, access: first.access,
                                    action: first.action, oldAction: nil, ids: [], removeIndexes: group,
                                    patterns: group.map { proposal.removals[$0].pattern }))
        }
        return rows
    }
}

// ------------------------------------------------------------------ sentences

public enum Words {
    public static func agentName(_ id: String) -> String {
        switch id {
        case "claude": return "Claude Code"
        case "codex": return "Codex"
        case "", "other": return "An agent"
        default: return id      // another agent the guard is in: its name
        }
    }

    public static func actionName(_ action: String) -> String {
        switch action {
        case "ask": return "Ask"
        case "flag": return "Flag"
        default: return "Block"
        }
    }

    static func verb(_ item: GuardedItem) -> String {
        switch item.category {
        case "read": return "read"
        case "edit": return "edit"
        case "run": return "run a command on"
        default: return "use \(item.tool) on"
        }
    }

    static func past(_ item: GuardedItem) -> String {
        switch item.category {
        case "read": return "read"
        case "edit": return "edited"
        case "run": return "ran a command on"
        default: return "used \(item.tool) on"
        }
    }

    /// "Claude Code tried to read", "Codex wanted to edit · you allowed it",
    /// "Claude Code read".
    public static func sentence(_ item: GuardedItem) -> String {
        let agent = agentName(item.agent)
        switch item.outcome {
        case "block":
            return "\(agent) tried to \(verb(item))"
        case "ask":
            let answer: String
            switch item.resolution {
            case "allowed": answer = " · you allowed it"
            case "denied": answer = " · you denied it"
            default: answer = ""
            }
            return "\(agent) wanted to \(verb(item))" + answer
        default:
            return "\(agent) \(past(item))"
        }
    }

    /// The detail page's heading: the sentence and the path.
    public static func heading(_ item: GuardedItem) -> String {
        item.target.isEmpty ? sentence(item) : sentence(item) + " " + item.target
    }

    public static func outcome(_ resolution: String) -> String {
        switch resolution {
        case "stopped": return "Stopped"
        case "wentAhead": return "Went ahead"
        case "allowed": return "You allowed it"
        case "denied": return "You denied it"
        case "pending": return "Waiting for you"
        default: return "Asked you"
        }
    }

    public static func explanation(_ item: GuardedItem) -> String {
        let agent = agentName(item.agent)
        switch item.outcome {
        case "block":
            return "Stopped before it ran. \(agent) was told the path is protected."
        case "ask":
            switch item.resolution {
            case "allowed": return "\(agent) was paused and you were asked. You allowed it."
            case "denied": return "\(agent) was paused and you were asked. You denied it."
            default: return "\(agent) was paused and you were asked."
            }
        default:
            return "It went ahead, and you were told."
        }
    }

    /// " · blocked" after the current call in "Around it in the session".
    public static func outcomeVerb(_ outcome: String) -> String {
        switch outcome {
        case "block": return "blocked"
        case "ask": return "asked about"
        default: return "flagged"
        }
    }

    /// What a Claude Code mode or Codex approval policy means.
    public static func modeDescription(_ value: String) -> String {
        switch value {
        case "acceptEdits": return "Edits without asking"
        case "plan": return "Plans only, changes nothing"
        case "bypassPermissions": return "Never asks"
        case "on-request": return "Asks when it needs more"
        case "untrusted": return "Asks for anything not known safe"
        case "on-failure": return "Asks when a sandboxed command fails"
        case "never": return "Never asks"
        default: return "Asks for most actions"
        }
    }
}

extension Permissions {
    /// A setting's value; "" when it isn't set.
    public func value(_ key: String) -> String {
        settings.first { $0.key == key }?.value ?? ""
    }

    /// Allow rules from the user's own or the managed settings.
    public var alwaysAllowed: [String] {
        rules.filter { $0.decision == "allow" && ($0.scope == "user" || $0.scope == "managed") }.map(\.rule)
    }

    /// The MODE column: Claude Code's mode, Codex's approval policy.
    public func modeText(agent: String) -> String {
        let v = value(agent == "codex" ? "approval" : "mode")
        return v.isEmpty ? "default" : v
    }

    public func sandboxText(agent: String) -> String {
        let v = value("sandbox")
        if v.isEmpty { return agent == "codex" ? "Default" : "Off" }
        if v == "off" { return "Off" }
        if v == "on" { return "On" }
        return v
    }
}

// ------------------------------------------------------------------ formatting

public enum Fmt {
    public static func number(_ n: Int) -> String {
        NumberFormatter.localizedString(from: NSNumber(value: n), number: .decimal)
    }

    /// English plurals: `%1` is the formatted count.
    public static func plural(_ n: Int, _ one: String, _ other: String) -> String {
        (n == 1 ? one : other).replacingOccurrences(of: "%1", with: number(n))
    }

    public static func time(ms: Int64) -> String {
        DateFormatter.localizedString(from: date(ms), dateStyle: .none, timeStyle: .short)
    }

    public static func date(_ ms: Int64) -> Date {
        Date(timeIntervalSince1970: Double(ms) / 1000)
    }

    /// A fixed-format local time: "HH:mm", "HH:mm:ss", "EEE HH:mm", ...
    public static func pattern(_ format: String, ms: Int64, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = timeZone
        formatter.dateFormat = format
        return formatter.string(from: date(ms))
    }

    public static func hm(_ ms: Int64) -> String { pattern("HH:mm", ms: ms) }
    public static func hms(_ ms: Int64) -> String { pattern("HH:mm:ss", ms: ms) }

    /// "14:02" today, "Tue 14:02" on another day.
    public static func shortStamp(_ ms: Int64, now: Int64, timeZone: TimeZone = .current) -> String {
        sameDay(ms, now, timeZone: timeZone) ? pattern("HH:mm", ms: ms, timeZone: timeZone)
            : pattern("EEE HH:mm", ms: ms, timeZone: timeZone)
    }

    /// "Today at 14:02:31", or "Tue 15 Dec at 14:02:31".
    public static func longStamp(_ ms: Int64, now: Int64, timeZone: TimeZone = .current) -> String {
        let day = sameDay(ms, now, timeZone: timeZone) ? "Today" : pattern("EEE d MMM", ms: ms, timeZone: timeZone)
        return day + " at " + pattern("HH:mm:ss", ms: ms, timeZone: timeZone)
    }

    /// The Activity subtitle's start: "15:00 yesterday" for a day's window,
    /// "Wednesday 15:00" for a week's.
    public static func windowStart(_ ms: Int64, now: Int64, hours: Int, timeZone: TimeZone = .current) -> String {
        if hours > 24 { return pattern("EEEE HH:mm", ms: ms, timeZone: timeZone) }
        let time = pattern("HH:mm", ms: ms, timeZone: timeZone)
        return time + (sameDay(ms, now, timeZone: timeZone) ? " today" : " yesterday")
    }

    public static func sameDay(_ a: Int64, _ b: Int64, timeZone: TimeZone = .current) -> Bool {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        return calendar.isDate(date(a), inSameDayAs: date(b))
    }
}
