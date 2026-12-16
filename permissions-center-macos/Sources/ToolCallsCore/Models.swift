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
    public let settings: [PermissionSetting]
    public let rules: [PermissionRule]
    public let projects: [ProjectSetting]
    public let projectKey: String // trust (Codex) | mode (Claude Code)
    public let hooks: Int
}

public struct AgentStats: Equatable {
    public let id: String
    public let name: String
    public let total: Int
    public let flagged: Int
    public let sessions: Int
    public let tools: [ToolCount]
    public let otherTools: Int
    /// 24 hourly counts, oldest first.
    public let hourly: [Int]
    /// The flagged share of each hour; each at most that hour's count.
    public let flaggedHourly: [Int]
    public let guardActivity: GuardActivity
    public let permissions: Permissions?
}

public struct Stats: Equatable {
    public let generatedAt: Int64 // milliseconds since 1970
    public let total: Int
    public let agents: [AgentStats]
}

public enum ParseError: Error {
    case badShape
}

enum Clean {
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

extension Stats {
    /// Parse collect.py's output. Throws when it isn't the expected shape.
    public static func parse(_ data: Data) throws -> Stats {
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rawAgents = root["agents"] as? [Any]
        else { throw ParseError.badShape }

        var agents: [AgentStats] = []
        var total = 0
        for item in rawAgents.prefix(16) {
            let a = (item as? [String: Any]) ?? [:]
            let tools = Clean.list(a["tools"], max: 40).map { t -> ToolCount in
                let n = Clean.count(t["count"])
                return ToolCount(name: Clean.text(t["name"], max: 80), count: n,
                                 flagged: min(Clean.count(t["flagged"]), n))
            }
            let rawHourly = a["hourly"] as? [Any]
            let rawFlagged = a["flaggedHourly"] as? [Any]
            var hourly: [Int] = []
            var flaggedHourly: [Int] = []
            for h in 0..<24 {
                let n = rawHourly.map { h < $0.count ? Clean.count($0[h]) : 0 } ?? 0
                let f = rawFlagged.map { h < $0.count ? Clean.count($0[h]) : 0 } ?? 0
                hourly.append(n)
                flaggedHourly.append(min(f, n))
            }
            let agentTotal = Clean.count(a["total"])
            agents.append(AgentStats(
                id: Clean.text(a["id"], max: 32),
                name: Clean.text(a["name"], max: 40),
                total: agentTotal,
                flagged: min(Clean.count(a["flagged"]), agentTotal),
                sessions: Clean.count(a["sessions"], cap: 100_000),
                tools: tools,
                otherTools: Clean.count(a["otherTools"]),
                hourly: hourly,
                flaggedHourly: flaggedHourly,
                guardActivity: parseGuardActivity(a["guard"]),
                permissions: parsePermissions(a["permissions"])
            ))
            total += agentTotal
        }
        return Stats(generatedAt: Int64(Clean.count(root["generatedAt"], cap: 1e15)), total: total, agents: agents)
    }

    static func parseGuardActivity(_ value: Any?) -> GuardActivity {
        guard let g = value as? [String: Any] else { return .empty }
        var recent: [GuardEvent] = []
        for e in Clean.list(g["recent"], max: 20) {
            let outcome = Clean.text(e["outcome"], max: 10)
            guard ["block", "ask", "flag"].contains(outcome) else { continue }
            recent.append(GuardEvent(ts: Int64(Clean.count(e["ts"], cap: 1e15)), tool: Clean.text(e["tool"], max: 80),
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
        return Permissions(settings: settings, rules: rules, projects: projects,
                           projectKey: (p["projectKey"] as? String) == "trust" ? "trust" : "mode",
                           hooks: Clean.count(p["hooks"], cap: 1000))
    }
}

// ------------------------------------------------------------------ guard

/// One agent-guard rule, from the live policy or a proposal.
public struct GuardRule: Equatable {
    public let id: String
    public let pattern: String
    public let access: String     // any | write
    public let action: String     // block | ask | flag
    public let reason: String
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
        return GuardStatus(enabled: (object["enabled"] as? Bool) ?? false, policy: policy, proposal: proposal,
                           hookClaude: (hooks["claude"] as? Bool) ?? false, hookCodex: (hooks["codex"] as? Bool) ?? false,
                           codexInstalled: (object["codexInstalled"] as? Bool) ?? false,
                           hasKey: (object["hasKey"] as? Bool) ?? false,
                           venvReady: (object["venvReady"] as? Bool) ?? false)
    }

    static func rules(_ value: Any?) -> [GuardRule] {
        Clean.list(value, max: 500).map { r in
            let access = Clean.text(r["access"], max: 10)
            let action = Clean.text(r["action"], max: 10)
            return GuardRule(id: Clean.text(r["id"], max: 40), pattern: Clean.text(r["pattern"], max: 300),
                             access: access == "write" ? "write" : "any",
                             action: ["block", "ask", "flag"].contains(action) ? action : "block",
                             reason: Clean.text(r["reason"], max: 200))
        }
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
        DateFormatter.localizedString(from: Date(timeIntervalSince1970: Double(ms) / 1000),
                                      dateStyle: .none, timeStyle: .short)
    }
}
