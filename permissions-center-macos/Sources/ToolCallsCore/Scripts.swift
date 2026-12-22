import Foundation

/// Where the Python scripts and interpreters are, and how to run them.
public enum Paths {
    static var env: [String: String] { ProcessInfo.processInfo.environment }
    static var home: String { FileManager.default.homeDirectoryForCurrentUser.path }

    /// collect.py and guard/: TOOL_CALLS_SCRIPTS, else the app bundle's
    /// Resources/scripts (build.sh puts them there), else the Omarchy
    /// plugin's folder beside this package, for `swift run` in a checkout.
    public static var scriptsDirectory: String {
        if let dir = env["TOOL_CALLS_SCRIPTS"], !dir.isEmpty { return dir }
        if let bundled = Bundle.main.resourceURL?.appendingPathComponent("scripts"),
           FileManager.default.fileExists(atPath: bundled.appendingPathComponent("collect.py").path) {
            return bundled.path
        }
        // This file is <checkout>/permissions-center-macos/Sources/ToolCallsCore/Scripts.swift.
        return URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()   // ToolCallsCore
            .deletingLastPathComponent()   // Sources
            .deletingLastPathComponent()   // permissions-center-macos
            .deletingLastPathComponent()   // checkout
            .appendingPathComponent("permissions-center-menu").path
    }

    public static func script(_ relative: String) -> String {
        scriptsDirectory + "/" + relative
    }

    /// The scripts run on Python 3.9 or newer. Homebrew's comes first: the
    /// python3 in /usr/bin is a stub until Apple's developer tools are installed.
    public static var python: String {
        if let python = env["TOOL_CALLS_PYTHON"], !python.isEmpty { return python }
        let candidates = ["/opt/homebrew/bin/python3", "/usr/local/bin/python3", home + "/.local/bin/python3", "/usr/bin/python3"]
        return candidates.first { FileManager.default.isExecutableFile(atPath: $0) } ?? "/usr/bin/python3"
    }

    /// The private venv `apply.py setup` creates for translate.py.
    public static var venvPython: String {
        let dataHome = env["XDG_DATA_HOME"].flatMap { $0.isEmpty ? nil : $0 } ?? home + "/.local/share"
        return dataHome + "/agent-guard/venv/bin/python"
    }

    /// An app opened from Finder gets a bare PATH; `apply.py setup` needs uv,
    /// which Homebrew or uv's installer put in these folders.
    public static var environment: [String: String] {
        var result = env
        let extra = ["/opt/homebrew/bin", "/usr/local/bin", home + "/.local/bin", home + "/.cargo/bin"]
        result["PATH"] = (extra + [result["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin"]).joined(separator: ":")
        return result
    }
}

public struct ScriptResult {
    public let status: Int32
    public let stdout: String
    public let stderr: String

    /// The JSON object the script printed, if it printed one.
    public var object: [String: Any]? {
        guard let data = stdout.trimmingCharacters(in: .whitespacesAndNewlines).data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        return object
    }

    /// The script's {"error": ...}, or a generic message when the output
    /// wasn't JSON at all; nil on success.
    public var errorMessage: String? {
        guard let object = object else { return "Something went wrong reading the guard's answer" }
        guard let error = object["error"], !(error is NSNull) else { return nil }
        return String("\(error)".prefix(300))
    }
}

/// Hands data back from a reader thread; only touched before and after the
/// DispatchGroup wait that orders those accesses.
private final class DataBox: @unchecked Sendable {
    var data = Data()
}

public enum ScriptRunner {
    /// Run a program to the end off the main thread. stdout and stderr are
    /// read while it runs, so large output can't fill a pipe and stall it.
    public static func run(_ executable: String, _ arguments: [String], stdin: String? = nil,
                           environment: [String: String]? = nil) async -> ScriptResult {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let process = Process()
                process.executableURL = URL(fileURLWithPath: executable)
                process.arguments = arguments
                if let environment = environment { process.environment = environment }
                let out = Pipe(), err = Pipe(), input = Pipe()
                process.standardOutput = out
                process.standardError = err
                process.standardInput = stdin == nil ? FileHandle.nullDevice : input
                do {
                    try process.run()
                } catch {
                    continuation.resume(returning: ScriptResult(status: -1, stdout: "", stderr: "\(error)"))
                    return
                }
                let group = DispatchGroup()
                if let stdin = stdin {
                    // Written on its own thread, so a large input can't block
                    // while the script waits for its output to be read.
                    // SIGPIPE is ignored app-wide and EPIPE swallowed here, so
                    // a script that exits without reading can't kill the app.
                    let writer = input.fileHandleForWriting
                    group.enter()
                    DispatchQueue.global(qos: .userInitiated).async {
                        try? writer.write(contentsOf: Data(stdin.utf8))
                        try? writer.close()
                        group.leave()
                    }
                }
                let errBox = DataBox()
                let errReader = err.fileHandleForReading
                group.enter()
                DispatchQueue.global(qos: .userInitiated).async {
                    errBox.data = errReader.readDataToEndOfFile()
                    group.leave()
                }
                let outData = out.fileHandleForReading.readDataToEndOfFile()
                group.wait()
                let errData = errBox.data
                process.waitUntilExit()
                continuation.resume(returning: ScriptResult(
                    status: process.terminationStatus,
                    stdout: String(decoding: outData, as: UTF8.self),
                    stderr: String(decoding: errData, as: UTF8.self)))
            }
        }
    }
}

/// The scripts the app runs, each the way the Omarchy plugin runs it.
public enum Scripts {
    /// The last 24 hours, or with 168 the last 7 days.
    public static func collect(hours: Int = 24) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("collect.py")] + collectArguments(hours: hours),
                               environment: Paths.environment)
    }

    static func collectArguments(hours: Int) -> [String] {
        hours == 168 ? ["--hours", "168"] : []
    }

    /// One guarded action's detail: `collect.py --event <id>`.
    /// The newest tool calls, for the live table: everyone's, one
    /// harness's (claude or codex), or one agent's.
    public static func live(agent: String? = nil) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("collect.py"), "--live"] + (agent.map { ["--agent", $0] } ?? []),
                               environment: Paths.environment)
    }

    /// Every agent seen in the last `hours`.
    public static func agents(hours: Int) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("collect.py"), "--agents", "--hours", String(hours)],
                               environment: Paths.environment)
    }

    /// Scan this Mac for other agents, or with `last` read the last scan's result.
    public static func discover(last: Bool = false) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("discover.py")] + (last ? ["--last"] : []),
                               environment: Paths.environment)
    }

    /// The agents active in the last `minutes` and the messages between them.
    public static func swarm(minutes: Int) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("collect.py"), "--swarm", "--minutes", String(minutes)],
                               environment: Paths.environment)
    }

    public static func event(id: String) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("collect.py"), "--event", id],
                               environment: Paths.environment)
    }

    /// apply.py status | apply | on | off | discard | setup | set-key, and
    /// the GuardCommand ones.
    public static func apply(_ arguments: [String], stdin: String? = nil) async -> ScriptResult {
        await ScriptRunner.run(Paths.python, ["-I", Paths.script("guard/apply.py")] + arguments,
                               stdin: stdin, environment: Paths.environment)
    }

    /// Only the API drafter needs the venv's SDK; Claude Code and Codex need plain python3.
    public static func translate(description: String, drafter: String) async -> ScriptResult {
        await ScriptRunner.run(drafter == "api" ? Paths.venvPython : Paths.python, ["-I", Paths.script("guard/translate.py")],
                               stdin: jsonLine(["description": description, "drafter": drafter]), environment: Paths.environment)
    }

    public static func setKey(_ key: String) async -> ScriptResult {
        await apply(["set-key"], stdin: jsonLine(["key": key]))
    }

    static func jsonLine(_ object: [String: String]) -> String {
        let data = (try? JSONSerialization.data(withJSONObject: object)) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self) + "\n"
    }
}

/// apply.py arguments for the commands that take ids.
public enum GuardCommand {
    /// Put the hook in another agent, or take it out: `govern pi`.
    public static func govern(_ id: String) -> [String] { ["govern", id] }
    public static func ungovern(_ id: String) -> [String] { ["ungovern", id] }

    /// Drop live rules: `remove-rule r1,r3`.
    public static func removeRule(_ ids: [String]) -> [String] {
        ["remove-rule", ids.joined(separator: ",")]
    }

    /// Change the action of proposed rules: `proposal-set r1,r2 block`.
    public static func proposalSet(_ ids: [String], action: String) -> [String] {
        ["proposal-set", ids.joined(separator: ","), action]
    }

    /// Put a pre-made policy's rules in the review: `stage-policy media`.
    public static func stagePolicy(_ id: String) -> [String] {
        ["stage-policy", id]
    }

    /// Take a pre-made policy's rules out of force: `remove-policy media`.
    public static func removePolicy(_ id: String) -> [String] {
        ["remove-policy", id]
    }

    /// How rules get drafted: `set-drafter api|claude|codex`.
    public static func setDrafter(_ name: String) -> [String] {
        ["set-drafter", name]
    }

    /// Keep live rules the proposal would remove: `proposal-keep 0,2`.
    public static func proposalKeep(_ indexes: [Int]) -> [String] {
        ["proposal-keep", indexes.map { String($0) }.joined(separator: ",")]
    }
}
