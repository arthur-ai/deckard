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
            "policy": ["rules": [["id": "r1", "pattern": "~/.ssh", "access": "weird", "action": "flag", "reason": "keys"]]],
            "proposed": ["summary": "s", "rules": [], "notes": ["check this"],
                         "remove": [["pattern": "~/Downloads", "access": "any", "action": "block", "reason": "d"]]],
            "hooks": ["claude": true, "codex": false],
            "codexInstalled": true, "hasKey": false, "venvReady": true,
        ])
        XCTAssertTrue(status.enabled)
        XCTAssertEqual(status.policy?.rules, [GuardRule(id: "r1", pattern: "~/.ssh", access: "any", action: "flag", reason: "keys")])
        XCTAssertEqual(status.proposal?.notes, ["check this"])
        XCTAssertEqual(status.proposal?.removals.map(\.pattern), ["~/Downloads"])
        XCTAssertTrue(status.hookClaude)
        XCTAssertFalse(status.hookCodex)
        XCTAssertTrue(status.venvReady)
    }

    func testMissingPolicy() {
        let status = GuardStatus.parse(["enabled": false, "policy": NSNull(), "proposed": NSNull()])
        XCTAssertNil(status.policy)
        XCTAssertNil(status.proposal)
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

    func testGuardStatusRuns() async {
        let result = await Scripts.apply(["status"])
        XCTAssertNil(result.errorMessage, result.stdout + result.stderr)
    }
}
