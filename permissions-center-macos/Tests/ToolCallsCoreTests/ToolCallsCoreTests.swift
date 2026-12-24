import XCTest
@testable import ToolCallsCore

final class StatsParsingTests: XCTestCase {
    func testParsesAgentsAndClampsFlaggedCounts() throws {
        let json = """
        {"generatedAt": 1797393211009, "hours": 24, "total": 7, "agents": [
          {"id": "claude", "name": "Claude Code", "total": 5, "flagged": 9, "sessions": 2,
           "tools": [{"name": "Bash", "count": 4, "flagged": 7}, {"name": "Read", "count": 1, "flagged": 1}],
           "otherTools": 0,
           "hourly": [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,4],
           "flaggedHourly": [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,3,2],
           "guard": {"block": 1, "ask": 0, "flag": 1, "recent": [
             {"ts": 1797393211009, "tool": "Read", "outcome": "flag", "target": "~/x", "rule": "~/x"},
             {"ts": 1797393211009, "tool": "Bash", "outcome": "nonsense", "target": "", "rule": ""}]},
           "permissions": {"settings": [{"key": "mode", "value": null}, {"key": "evil", "value": "x"}],
                           "rules": [{"decision": "deny", "rule": "Read(~/.ssh/**)", "scope": "user"},
                                     {"decision": "maybe", "rule": "x", "scope": "user"}],
                           "projects": [{"path": "~/code", "value": "acceptEdits"}], "projectKey": "mode", "hooks": 1}},
          {"id": "codex", "name": "Codex", "total": -3, "tools": "not a list", "hourly": [1, "2", -1]}
        ]}
        """
        let stats = try Stats.parse(Data(json.utf8))
        XCTAssertEqual(stats.total, 5)           // agent totals are summed, negatives are 0
        XCTAssertEqual(stats.agents.count, 2)

        let claude = stats.agents[0]
        XCTAssertEqual(claude.flagged, 5)        // at most the total
        XCTAssertEqual(claude.tools[0], ToolCount(name: "Bash", count: 4, flagged: 4))
        XCTAssertEqual(claude.tools[1], ToolCount(name: "Read", count: 1, flagged: 1))
        XCTAssertEqual(claude.hourly.count, 24)
        XCTAssertEqual(claude.flaggedHourly[22], 1)   // at most that hour's count
        XCTAssertEqual(claude.flaggedHourly[23], 2)
        XCTAssertEqual(claude.guardActivity.total, 2)
        XCTAssertEqual(claude.guardActivity.recent.count, 1)   // unknown outcome dropped
        XCTAssertEqual(claude.permissions?.settings, [PermissionSetting(key: "mode", value: "")])
        XCTAssertEqual(claude.permissions?.rules.count, 1)
        XCTAssertEqual(claude.permissions?.projectKey, "mode")

        let codex = stats.agents[1]
        XCTAssertEqual(codex.total, 0)
        XCTAssertEqual(codex.tools, [])
        XCTAssertEqual(Array(codex.hourly.prefix(4)), [1, 2, 0, 0])
        XCTAssertNil(codex.permissions)
        XCTAssertEqual(codex.guardActivity, .empty)
    }

    func testParsesWindowGuardedAndCategories() throws {
        let json = """
        {"generatedAt": 1797393211009, "hours": 168, "bucketHours": 6, "total": 3, "agents": [
          {"id": "claude", "name": "Claude Code", "total": 3, "sessions": 1, "busiestHour": 14,
           "categories": {"read": 1, "run": 2, "edit": 0, "other": -4},
           "tools": [], "otherTools": 0, "hourly": [1, 2], "flaggedHourly": [5, 1],
           "guard": {"block": 1, "ask": 0, "flag": 0},
           "permissions": {"file": "~/.claude/settings.json", "settings": [], "rules": [], "projects": [],
                           "projectKey": "mode", "hooks": 0}},
          {"id": "codex", "name": "Codex", "total": 0, "busiestHour": null}
        ],
        "guarded": [
          {"id": "1797393211009-ab", "ts": 1797393211009, "agent": "claude", "tool": "Read", "category": "read",
           "outcome": "block", "target": "~/.ssh/id_ed25519",
           "rule": {"name": "SSH keys", "pattern": "~/.ssh/**", "action": "block", "builtin": false},
           "resolution": "stopped"},
          {"id": "x", "ts": 1, "agent": "evil", "tool": "T", "category": "weird", "outcome": "ask",
           "rule": "not an object", "resolution": "maybe"},
          {"id": "y", "outcome": "explode"}
        ],
        "ruleHits": {"~/.ssh/**": 2, "~/x": -1}, "builtinHits": 3}
        """
        let stats = try Stats.parse(Data(json.utf8))
        XCTAssertEqual(stats.hours, 168)
        XCTAssertEqual(stats.bucketHours, 6)
        XCTAssertEqual(stats.buckets, 28)
        let claude = stats.agents[0]
        XCTAssertEqual(claude.hourly.count, 28)
        XCTAssertEqual(Array(claude.flaggedHourly.prefix(2)), [1, 1])   // at most that bucket's count
        XCTAssertEqual(claude.busiestHour, 14)
        XCTAssertEqual(claude.categories, Categories(read: 1, run: 2, edit: 0, other: 0))
        XCTAssertEqual(claude.categories.ordered.map(\.key), ["run", "read", "edit", "other"])
        XCTAssertEqual(claude.permissions?.file, "~/.claude/settings.json")
        XCTAssertNil(stats.agents[1].busiestHour)

        XCTAssertEqual(stats.guarded.count, 2)                // unknown outcome dropped
        XCTAssertEqual(stats.guarded[0].rule, GuardedRuleRef(name: "SSH keys", pattern: "~/.ssh/**", action: "block", builtin: false))
        XCTAssertEqual(stats.guarded[1].agent, "other")
        XCTAssertEqual(stats.guarded[1].category, "other")
        XCTAssertEqual(stats.guarded[1].resolution, "unknown")
        XCTAssertEqual(stats.guarded[1].rule.action, "ask")   // the outcome, when the rule says nothing
        XCTAssertEqual(stats.hits(["~/.ssh/**", "~/x", "~/none"]), 2)
        XCTAssertEqual(stats.builtinHits, 3)
        XCTAssertEqual(stats.recentGuarded(hours: 24).map(\.id), ["1797393211009-ab"])
    }

    func testOldOutputStillParses() throws {
        // Without hours/bucketHours: a day in 24 hourly buckets; bad bucket sizes fall back.
        let stats = try Stats.parse(Data("{\"agents\": [{\"hourly\": [1]}], \"bucketHours\": 7}".utf8))
        XCTAssertEqual(stats.hours, 24)
        XCTAssertEqual(stats.bucketHours, 1)
        XCTAssertEqual(stats.agents[0].hourly.count, 24)
        XCTAssertEqual(stats.guarded, [])
        XCTAssertEqual(stats.agents[0].categories, .empty)
    }

    func testAxisLabels() throws {
        let utc = TimeZone(identifier: "UTC")!
        // 2026-12-16 14:30 UTC.
        let now: Int64 = 1_797_431_400_000
        let day = try Stats.parse(Data("{\"generatedAt\": \(now), \"agents\": []}".utf8))
        let labels = day.axisLabels(timeZone: utc)
        XCTAssertEqual(labels.count, 8)
        XCTAssertEqual(labels[0], AxisLabel(index: 0, text: "14:00"))
        XCTAssertEqual(labels[1], AxisLabel(index: 3, text: "17:00"))
        let week = try Stats.parse(Data("{\"generatedAt\": \(now), \"hours\": 168, \"bucketHours\": 6, \"agents\": []}".utf8))
        XCTAssertEqual(week.axisLabels(timeZone: utc).count, 7)
    }

    func testRejectsWrongShape() {
        XCTAssertThrowsError(try Stats.parse(Data("[]".utf8)))
        XCTAssertThrowsError(try Stats.parse(Data("{\"agents\": 3}".utf8)))
        XCTAssertThrowsError(try Stats.parse(Data("not json".utf8)))
    }

    func testBoundsLongStrings() throws {
        let long = String(repeating: "a", count: 500)
        let json = "{\"agents\": [{\"name\": \"\(long)\", \"tools\": [{\"name\": \"\(long)\", \"count\": 1}]}]}"
        let agent = try Stats.parse(Data(json.utf8)).agents[0]
        XCTAssertEqual(agent.name.count, 40)
        XCTAssertEqual(agent.tools[0].name.count, 80)
    }
}

final class GuardStatusTests: XCTestCase {
    func testParsesStatus() {
        let status = GuardStatus.parse([
            "enabled": true,
            "policy": ["rules": [["id": "r1", "pattern": "~/.ssh", "access": "weird", "action": "flag", "reason": "keys"],
                                 ["id": "r2", "pattern": "~/.aws", "access": "write", "action": "nope", "name": "Cloud"]]],
            "proposed": ["summary": "s", "rules": [Any](), "notes": ["check this"],
                         "remove": [["pattern": "~/Downloads", "access": "any", "action": "block", "reason": "d"]]],
            "hooks": ["claude": true, "codex": false],
            "codexInstalled": true, "hasKey": false, "venvReady": true,
            "drafter": "claude", "drafters": ["api": true, "claude": true, "codex": "yes"],
        ])
        XCTAssertTrue(status.enabled)
        XCTAssertEqual(status.policy?.rules, [
            GuardRule(id: "r1", pattern: "~/.ssh", access: "any", action: "flag", reason: "keys"),
            GuardRule(id: "r2", pattern: "~/.aws", access: "write", action: "block", reason: "", name: "Cloud"),
        ])
        XCTAssertEqual(status.proposal?.notes, ["check this"])
        XCTAssertEqual(status.proposal?.removals.map(\.pattern), ["~/Downloads"])
        XCTAssertTrue(status.hookClaude)
        XCTAssertFalse(status.hookCodex)
        XCTAssertTrue(status.venvReady)
        XCTAssertEqual(status.drafter, "claude")
        XCTAssertEqual(status.drafters, ["api": true, "claude": true, "codex": false])
        XCTAssertTrue(status.drafterReady)
        XCTAssertEqual(GuardStatus.parse(["drafter": "gpt"]).drafter, "api")
        XCTAssertFalse(GuardStatus.parse([:]).drafterReady)
        XCTAssertEqual(GuardCommand.setDrafter("codex"), ["set-drafter", "codex"])
    }

    func testMissingPolicy() {
        let status = GuardStatus.parse(["enabled": false, "policy": NSNull(), "proposed": NSNull()])
        XCTAssertNil(status.policy)
        XCTAssertNil(status.proposal)
    }
}

final class EventDetailTests: XCTestCase {
    func testParsesDetail() throws {
        let detail = try EventDetail.parse([
            "event": ["id": "1797393211009-ab", "ts": 1797393211009, "agent": "codex", "tool": "apply_patch",
                      "category": "edit", "outcome": "ask", "target": "~/projects/api/.env",
                      "rule": ["name": "Environment files", "pattern": "**/.env*", "action": "ask", "builtin": false],
                      "resolution": "allowed"],
            "input": "{\n  \"path\": \"x\"\n}", "cwd": "~/projects/api", "mode": "on-request",
            "session": ["started": 1797390000000, "actions": 212],
            "around": [["ts": 1797393200000, "kind": "tool", "name": "shell", "text": "ls", "current": false],
                       ["ts": NSNull(), "kind": "message", "name": "message", "text": "hi", "current": true]],
            "log": "~/.codex/sessions/a.jsonl", "logPath": "/Users/me/.codex/sessions/a.jsonl",
        ])
        XCTAssertEqual(detail.event.agent, "codex")
        XCTAssertEqual(detail.session, SessionInfo(started: 1797390000000, actions: 212))
        XCTAssertEqual(detail.around.count, 2)
        XCTAssertNil(detail.around[1].ts)
        XCTAssertTrue(detail.around[1].current)
        XCTAssertEqual(detail.around[1].kind, "message")
        XCTAssertEqual(detail.logPath, "/Users/me/.codex/sessions/a.jsonl")
    }

    func testNoLogAndErrors() throws {
        let detail = try EventDetail.parse([
            "event": ["id": "a", "ts": 1, "outcome": "flag", "rule": [String: Any]()],
            "input": "", "session": NSNull(), "around": [Any](), "log": "", "logPath": "relative/path",
        ])
        XCTAssertNil(detail.session)
        XCTAssertEqual(detail.logPath, "")     // only absolute paths are opened
        XCTAssertThrowsError(try EventDetail.parse(["error": "That action is no longer in the guard's log."])) { error in
            XCTAssertEqual(error as? DetailError, .message("That action is no longer in the guard's log."))
        }
        XCTAssertThrowsError(try EventDetail.parse(["event": "nope"]))
    }
}

final class RuleRowTests: XCTestCase {
    private func rule(_ id: String, _ pattern: String, name: String = "", access: String = "any",
                      action: String = "block", reason: String = "") -> GuardRule {
        GuardRule(id: id, pattern: pattern, access: access, action: action, reason: reason, name: name)
    }

    func testDisplayName() {
        XCTAssertEqual(rule("r1", "~/x", name: "N", reason: "R").displayName, "N")
        XCTAssertEqual(rule("r1", "~/x", reason: "R").displayName, "R")
        XCTAssertEqual(rule("r1", "~/x").displayName, "~/x")
    }

    func testGroupsRules() {
        let rows = RuleRows.group([
            rule("r1", "~/.aws/**", name: "Cloud credentials"),
            rule("r2", "~/.ssh/**", name: "SSH keys"),
            rule("r3", "~/.config/gcloud/**", name: "Cloud credentials"),
            rule("r4", "~/.config/gcloud/x", name: "Cloud credentials", access: "write"),
            rule("r5", "~/old", reason: "Old"),
        ])
        XCTAssertEqual(rows.map(\.name), ["Cloud credentials", "SSH keys", "Cloud credentials", "Old"])
        XCTAssertEqual(rows[0].ids, ["r1", "r3"])
        XCTAssertEqual(rows[0].pathsText, "~/.aws/** · ~/.config/gcloud/**")
        XCTAssertTrue(rows[2].writeOnly)
        XCTAssertFalse(rows[0].writeOnly)
    }

    func testProposalRows() {
        let live = [
            rule("r1", "~/Documents/Taxes/**", name: "Tax documents", action: "flag"),
            rule("r2", "~/Downloads/scans/**", name: "Old scans"),
            rule("r3", "~/.ssh/**", name: "SSH keys"),
        ]
        let proposal = GuardProposal(
            summary: "s",
            rules: [
                rule("r1", "~/.mozilla/**", name: "Browser profiles"),
                rule("r2", "~/.config/chromium/**", name: "Browser profiles"),
                rule("r3", "~/Documents/Taxes/**", name: "Tax documents", action: "block"),
                rule("r4", "~/.ssh/**", name: "SSH keys"),
            ],
            removals: [rule("", "~/Downloads/scans/**", name: "Old scans"), rule("", "~/a", name: "A"),
                       rule("", "~/Downloads/scans/x", name: "Old scans")],
            notes: [])
        let rows = RuleRows.proposal(proposal, live: live)
        XCTAssertEqual(rows.map(\.kind), [.add, .change, .change, .remove, .remove])
        XCTAssertEqual(rows[0].ids, ["r1", "r2"])
        XCTAssertNil(rows[0].oldAction)
        XCTAssertEqual(rows[1].oldAction, "flag")     // Flag → Block
        XCTAssertEqual(rows[1].action, "block")
        XCTAssertNil(rows[2].oldAction)               // same action: no arrow
        XCTAssertEqual(rows[3].removeIndexes, [0, 2])
        XCTAssertEqual(rows[3].name, "Old scans")
        XCTAssertEqual(rows[4].removeIndexes, [1])
    }

    func testGuardCommands() {
        XCTAssertEqual(GuardCommand.removeRule(["r1", "r3"]), ["remove-rule", "r1,r3"])
        XCTAssertEqual(GuardCommand.proposalSet(["r1", "r2"], action: "ask"), ["proposal-set", "r1,r2", "ask"])
        XCTAssertEqual(GuardCommand.proposalKeep([0, 2]), ["proposal-keep", "0,2"])
        XCTAssertEqual(Scripts.collectArguments(hours: 168), ["--hours", "168"])
        XCTAssertEqual(Scripts.collectArguments(hours: 24), [])
    }
}

final class WordsTests: XCTestCase {
    private func item(agent: String = "claude", tool: String = "Read", category: String = "read",
                      outcome: String = "block", resolution: String = "stopped") -> GuardedItem {
        GuardedItem(id: "1", ts: 0, agent: agent, tool: tool, category: category, outcome: outcome,
                    target: "~/.ssh/id_ed25519",
                    rule: GuardedRuleRef(name: "SSH keys", pattern: "~/.ssh/**", action: outcome, builtin: false),
                    resolution: resolution)
    }

    func testSentences() {
        XCTAssertEqual(Words.sentence(item()), "Claude Code tried to read")
        XCTAssertEqual(Words.heading(item()), "Claude Code tried to read ~/.ssh/id_ed25519")
        XCTAssertEqual(Words.sentence(item(agent: "codex", tool: "apply_patch", category: "edit", outcome: "ask", resolution: "allowed")),
                       "Codex wanted to edit · you allowed it")
        XCTAssertEqual(Words.sentence(item(category: "run", outcome: "ask", resolution: "denied")),
                       "Claude Code wanted to run a command on · you denied it")
        XCTAssertEqual(Words.sentence(item(outcome: "ask", resolution: "pending")), "Claude Code wanted to read")
        XCTAssertEqual(Words.sentence(item(outcome: "flag")), "Claude Code read")
        XCTAssertEqual(Words.sentence(item(category: "edit", outcome: "flag")), "Claude Code edited")
        XCTAssertEqual(Words.sentence(item(category: "run", outcome: "flag")), "Claude Code ran a command on")
        XCTAssertEqual(Words.sentence(item(tool: "WebFetch", category: "other", outcome: "flag")), "Claude Code used WebFetch on")
        XCTAssertEqual(Words.sentence(item(tool: "WebFetch", category: "other")), "Claude Code tried to use WebFetch on")
    }

    func testOutcomesAndExplanations() {
        XCTAssertEqual(Words.outcome("stopped"), "Stopped")
        XCTAssertEqual(Words.outcome("wentAhead"), "Went ahead")
        XCTAssertEqual(Words.outcome("allowed"), "You allowed it")
        XCTAssertEqual(Words.outcome("denied"), "You denied it")
        XCTAssertEqual(Words.outcome("pending"), "Waiting for you")
        XCTAssertEqual(Words.outcome("unknown"), "Asked you")
        XCTAssertEqual(Words.explanation(item()), "Stopped before it ran. Claude Code was told the path is protected.")
        XCTAssertEqual(Words.explanation(item(outcome: "ask", resolution: "allowed")),
                       "Claude Code was paused and you were asked. You allowed it.")
        XCTAssertEqual(Words.explanation(item(outcome: "ask", resolution: "unknown")),
                       "Claude Code was paused and you were asked.")
        XCTAssertEqual(Words.explanation(item(outcome: "flag")), "It went ahead, and you were told.")
    }

    func testPermissionsText() {
        let codex = Permissions(file: "~/.codex/config.toml",
                                settings: [PermissionSetting(key: "approval", value: "on-request"),
                                           PermissionSetting(key: "sandbox", value: "")],
                                rules: [PermissionRule(decision: "allow", rule: "uv run", scope: "user"),
                                        PermissionRule(decision: "allow", rule: "x", scope: "~/proj"),
                                        PermissionRule(decision: "deny", rule: "y", scope: "user")],
                                projects: [], projectKey: "trust", hooks: 0)
        XCTAssertEqual(codex.modeText(agent: "codex"), "on-request")
        XCTAssertEqual(Words.modeDescription("on-request"), "Asks when it needs more")
        XCTAssertEqual(codex.sandboxText(agent: "codex"), "Default")
        XCTAssertEqual(codex.alwaysAllowed, ["uv run"])
        let claude = Permissions(file: "", settings: [PermissionSetting(key: "mode", value: ""),
                                                      PermissionSetting(key: "sandbox", value: "off")],
                                 rules: [], projects: [], projectKey: "mode", hooks: 0)
        XCTAssertEqual(claude.modeText(agent: "claude"), "default")
        XCTAssertEqual(Words.modeDescription("default"), "Asks for most actions")
        XCTAssertEqual(claude.sandboxText(agent: "claude"), "Off")
    }

    func testStamps() {
        let utc = TimeZone(identifier: "UTC")!
        let now: Int64 = 1_797_431_400_000          // Wed 2026-12-16 14:30 UTC
        XCTAssertEqual(Fmt.shortStamp(now - 60_000, now: now, timeZone: utc), "14:29")
        XCTAssertEqual(Fmt.shortStamp(now - 86_400_000, now: now, timeZone: utc), "Tue 14:30")
        XCTAssertEqual(Fmt.longStamp(now, now: now, timeZone: utc), "Today at 14:30:00")
        XCTAssertEqual(Fmt.windowStart(now - 86_400_000, now: now, hours: 24, timeZone: utc), "14:30 yesterday")
        XCTAssertEqual(Fmt.windowStart(now - 7 * 86_400_000, now: now, hours: 168, timeZone: utc), "Wednesday 14:30")
    }
}

final class ScriptResultTests: XCTestCase {
    func testErrorMessage() {
        XCTAssertNil(ScriptResult(status: 0, stdout: "{\"ok\": true}\n", stderr: "").errorMessage)
        XCTAssertEqual(ScriptResult(status: 1, stdout: "{\"error\": \"nope\"}", stderr: "").errorMessage, "nope")
        XCTAssertNotNil(ScriptResult(status: 1, stdout: "Traceback", stderr: "").errorMessage)
    }

    func testPlural() {
        XCTAssertEqual(Fmt.plural(1, "%1 rule", "%1 rules"), "1 rule")
        XCTAssertEqual(Fmt.plural(2, "%1 rule", "%1 rules"), "2 rules")
    }
}

/// Runs the real collect.py, so it needs the scripts beside the package and a
/// python3 (see Paths). It reads this machine's agent logs and changes nothing.
final class CollectorTests: XCTestCase {
    func testCollectorOutputParses() async throws {
        let result = await Scripts.collect()
        XCTAssertEqual(result.status, 0, result.stderr)
        let stats = try Stats.parse(Data(result.stdout.utf8))
        XCTAssertEqual(Set(stats.agents.map(\.id)), ["claude", "codex"])
    }

    func testWeekOutputParses() async throws {
        let result = await Scripts.collect(hours: 168)
        XCTAssertEqual(result.status, 0, result.stderr)
        let stats = try Stats.parse(Data(result.stdout.utf8))
        XCTAssertEqual(stats.hours, 168)
        XCTAssertEqual(stats.agents.first?.hourly.count, 28)
    }

    func testUnknownEventIsAnError() async throws {
        let result = await Scripts.event(id: "0000000000-zz")
        let object = try XCTUnwrap(result.object)
        XCTAssertThrowsError(try EventDetail.parse(object))
    }

    func testGuardStatusRuns() async {
        let result = await Scripts.apply(["status"])
        XCTAssertNil(result.errorMessage, result.stdout + result.stderr)
    }
}

final class LiveCallParsingTests: XCTestCase {
    func testParsesAndBoundsLiveCalls() {
        let object: [String: Any] = ["generatedAt": 1, "calls": [
            ["id": "toolu_1", "ts": 1_797_652_512_221, "agent": "claude", "tool": "mcp__ccd_turn__update_plan",
             "category": "other", "text": String(repeating: "x", count: 900), "project": "~/arthur/deckard/",
             "status": "done", "guard": NSNull()],
            ["id": "call_2", "ts": -5, "agent": "Some <b>one", "tool": "Bash", "category": "weird",
             "text": "rm -rf ~/x", "project": "", "status": "exploded",
             "guard": ["outcome": "block", "event": "1797652512221-ab12", "rule": "Private notes"]],
            ["id": "call_3", "agent": "codex", "guard": ["outcome": "ask", "event": "not an id"]],
            ["id": "", "tool": "dropped"],
        ]]
        let calls = LiveCall.parseList(object)
        XCTAssertEqual(calls.count, 3)
        XCTAssertEqual(calls[0].shortTool, "update_plan")
        XCTAssertEqual(calls[0].projectName, "deckard")
        XCTAssertEqual(calls[0].text.count, 300)
        XCTAssertNil(calls[0].guardOutcome)
        XCTAssertEqual(calls[1].agent, "other")
        XCTAssertEqual(calls[1].ts, 0)
        XCTAssertEqual(calls[1].category, "other")
        XCTAssertEqual(calls[1].status, "unknown")
        XCTAssertEqual(calls[1].guardOutcome, "block")
        XCTAssertEqual(calls[1].guardEvent, "1797652512221-ab12")
        XCTAssertEqual(calls[2].guardOutcome, "ask")
        XCTAssertEqual(calls[2].guardEvent, "")
    }

    func testLiveScriptRuns() async {
        let result = await Scripts.live()
        XCTAssertNotNil(result.object?["calls"] as? [Any], result.stdout + result.stderr)
    }
}

final class SwarmTests: XCTestCase {
    func testParsesAndBoundsTheSwarm() {
        let object: [String: Any] = ["minutes": 60, "nodes": [
            ["id": "claude:s1", "agent": "claude", "kind": "session", "label": "deckard", "calls": 12, "active": true,
             "firstTs": 1000, "lastTs": 5000],
            ["id": "claude:agent:a1", "agent": "claude", "kind": "subagent", "label": "Explore", "parent": "claude:s1",
             "detail": String(repeating: "d", count: 500), "finished": true],
            ["id": "codex:run:x", "agent": "codex", "kind": "weird", "parent": "missing"],
            ["id": "", "label": "dropped"],
        ], "edges": [
            ["from": "claude:s1", "to": "claude:agent:a1", "kind": "agent", "events": [
                ["ts": 2000, "dir": "out", "text": "Find the files"], ["ts": 4000, "dir": "back", "text": "Done"],
                ["ts": 4500, "dir": "sideways"]]],
            ["from": "claude:s1", "to": "nobody", "events": [["ts": 1, "dir": "out"]]],
        ]]
        let graph = SwarmGraph.parse(object)
        XCTAssertEqual(graph.nodes.count, 3)
        XCTAssertEqual(graph.nodes[1].detail.count, 160)
        XCTAssertEqual(graph.nodes[2].kind, "session")
        XCTAssertEqual(graph.nodes[2].parent, "")
        XCTAssertEqual(graph.edges.count, 1)
        XCTAssertEqual(graph.edges[0].events.map(\.dir), ["out", "back", "out"])
        XCTAssertTrue(graph.nodes[0].active)
    }

    func testLayoutPutsTreesAboveSolosAndInsideTheArea() {
        let nodes = [
            SwarmNode(id: "root", firstTs: 1),
            SwarmNode(id: "a", kind: "subagent", parent: "root", firstTs: 2),
            SwarmNode(id: "b", kind: "subagent", parent: "root", firstTs: 3),
            SwarmNode(id: "c", kind: "subagent", parent: "a", firstTs: 4),
            SwarmNode(id: "solo1", lastTs: 9),
            SwarmNode(id: "solo2", lastTs: 8),
        ]
        let layout = SwarmLayout.compute(nodes, width: 800, height: 600)
        XCTAssertEqual(layout.positions.count, nodes.count)
        let soloTop = try? XCTUnwrap(layout.soloTop)
        for (id, p) in layout.positions {
            XCTAssertTrue((0...800).contains(p.x) && (0...600).contains(p.y), id)
            if id.hasPrefix("solo") { XCTAssertGreaterThanOrEqual(p.y, soloTop ?? 0) }
            else { XCTAssertLessThan(p.y, soloTop ?? 600) }
        }
        // The grandchild sits further from the root than its parent does.
        let root = layout.positions["root"]!, a = layout.positions["a"]!, c = layout.positions["c"]!
        XCTAssertGreaterThan(hypot(c.x - root.x, c.y - root.y), hypot(a.x - root.x, a.y - root.y))
        XCTAssertTrue(SwarmLayout.compute([], width: 800, height: 600).positions.isEmpty)
    }

    func testSwarmScriptRuns() async {
        let result = await Scripts.swarm(minutes: 15)
        XCTAssertNotNil(result.object?["nodes"] as? [Any], result.stdout + result.stderr)
    }
}

final class AgentListTests: XCTestCase {
    func testParsesAndGroupsAgentsUnderTheirSessions() {
        let object: [String: Any] = ["agents": [
            ["id": "claude:s1", "agent": "claude", "kind": "session", "label": "deckard", "lastTs": 100, "messages": 3],
            ["id": "claude:s2", "agent": "claude", "kind": "session", "label": "engine", "lastTs": 500],
            ["id": "claude:agent:a", "agent": "claude", "kind": "subagent", "label": "Explore", "parent": "claude:s1", "lastTs": 900],
            ["id": "codex:run:x", "agent": "codex", "kind": "run", "parent": "claude:agent:a", "lastTs": 50],
            ["id": "codex:orphan", "agent": "codex", "kind": "subagent", "parent": "codex:gone", "lastTs": 10],
        ]]
        let agents = AgentList.parse(object)
        XCTAssertEqual(agents.count, 5)
        XCTAssertEqual(agents[0].messages, 3)
        XCTAssertEqual(agents[4].parent, "")
        let grouped = AgentList.grouped(agents)
        XCTAssertEqual(grouped.map(\.node.id), ["claude:s2", "claude:s1", "claude:agent:a", "codex:run:x", "codex:orphan"])
        XCTAssertEqual(grouped.map(\.depth), [0, 0, 1, 2, 0])
    }

    func testHarnessCountsRunningInstancesButNotSubagents() {
        let agents = AgentList.parse(["agents": [
            ["id": "claude:a", "agent": "claude", "kind": "session", "running": true, "active": true, "calls": 3, "lastTs": 10],
            ["id": "claude:b", "agent": "claude", "kind": "session", "running": true, "calls": 1, "lastTs": 30],
            ["id": "claude:c", "agent": "claude", "kind": "session", "calls": 2, "lastTs": 20],
            ["id": "claude:agent:d", "agent": "claude", "kind": "subagent", "running": true, "active": true, "calls": 4, "parent": "claude:a"],
            ["id": "codex:e", "agent": "codex", "kind": "session", "calls": 9],
        ]])
        let claude = Harness(id: "claude", agents: agents)
        XCTAssertEqual([claude.running, claude.working, claude.instances, claude.subagents, claude.calls], [2, 1, 3, 1, 10])
        XCTAssertEqual(claude.lastTs, 30)
        XCTAssertEqual(Harness(id: "codex", agents: agents).running, 0)
        XCTAssertEqual(Harness.of("codex:e"), "codex")
        XCTAssertEqual(Harness.of("claude:agent:d"), "claude")
        XCTAssertEqual(Harness.of("gemini-cli:m1"), "gemini-cli")
        XCTAssertEqual(Harness.of("<b>:x"), "claude")
    }

    func testLiveCallsCarryTheirAgent() {
        let calls = LiveCall.parseList(["calls": [["id": "t1", "ts": 1, "agentId": "claude:agent:a"]]])
        XCTAssertEqual(calls.first?.agentId, "claude:agent:a")
    }

    func testAgentScriptsRun() async {
        let list = await Scripts.agents(hours: 24)
        XCTAssertNotNil(list.object?["agents"] as? [Any], list.stdout + list.stderr)
        let calls = await Scripts.live(agent: "claude:none")
        XCTAssertNotNil(calls.object?["calls"] as? [Any], calls.stdout + calls.stderr)
    }
}

final class DiscoveryTests: XCTestCase {
    func testParse() {
        XCTAssertNil(Discovery.parse([:]))      // before the first scan
        let found = Discovery.parse([
            "scannedAt": 1000, "specVersion": "0.20.1", "known": 75,
            "agents": [["id": "pi", "name": "Pi", "type": "Coding agent", "traceOnly": true, "new": true,
                        "evidence": [["route": "state_dirs", "id": "/Users/a/.pi/", "path": "/Users/a/.pi/"]]],
                       ["name": "no id"]],
            "gaps": [["source": "containers", "reason": "error"]],
        ])
        XCTAssertEqual(found?.agents.map(\.id), ["pi"])
        XCTAssertEqual(found?.agents.first?.status, "Settings folder only")
        XCTAssertEqual(found?.agents.first?.evidence.first?.text, "Settings folder: /Users/a/.pi/")
        XCTAssertEqual(found?.gaps, ["containers"])
        XCTAssertTrue(Discovery.failure(["error": "osquery"]).contains("brew install"))
        XCTAssertNotEqual(Discovery.failure(nil), "")
    }

    func testGoverned() {
        let agents = GuardStatus.parse(["agents": [
            "pi": ["name": "Pi", "state": "on", "canAsk": true, "through": "", "step": "Restart Pi.", "note": ""],
            "claude-desktop": ["name": "Claude Desktop", "state": "through", "partly": true, "through": "claude"],
            "claude": ["name": "Claude Code", "state": "on", "canAsk": true],
            "codex": ["name": "Codex", "state": "off"],
            "odd": ["name": "Odd", "state": "weird"],
        ]]).agents
        XCTAssertEqual(Set(agents.keys), ["pi", "claude-desktop", "claude", "codex"])
        XCTAssertEqual(agents["codex"]?.rowNote(Harness(id: "codex", agents: []))?.text, "Not governed")
        XCTAssertTrue(GovernedAgent.about(agents["codex"]).contains("still lists"))
        XCTAssertEqual(GovernedAgent.label(agents["pi"]), "Governed")
        XCTAssertEqual(GovernedAgent.label(agents["claude-desktop"]), "Partly governed")
        XCTAssertEqual(GovernedAgent.label(agents["dia"]), "Can't govern yet")
        XCTAssertEqual(GovernedAgent.listed(agents, found: []), ["pi"])
        XCTAssertEqual(agents["pi"]?.rowNote(Harness(id: "pi", agents: []))?.text, "No tool calls yet")
        XCTAssertEqual(GuardCommand.govern("pi"), ["govern", "pi"])
    }
}

final class PremadePolicyTests: XCTestCase {
    func testStatusCarriesPolicies() {
        let status = GuardStatus.parse(["policies": [
            ["id": "media", "title": "Don't access my media", "description": "d", "state": "added",
             "rules": [["pattern": "~/Pictures", "access": "any", "action": "block"],
                       ["pattern": "~/Music", "access": "any", "action": "ask"]]],
            ["id": "Bad id;", "title": "x", "state": "added", "rules": []],
            ["id": "secrets", "title": "Keys", "state": "weird", "rules": []],
        ]])
        XCTAssertEqual(status.policies.map(\.id), ["media", "secrets"])
        XCTAssertEqual(status.policies[0].state, "added")
        XCTAssertEqual(status.policies[0].actions, ["block", "ask"])
        XCTAssertEqual(status.policies[1].state, "none")
        XCTAssertEqual(GuardCommand.stagePolicy("media"), ["stage-policy", "media"])
    }
}
