import Foundation
import ToolCallsCore

/// Runs collect.py and holds its checked result. Shared by the menu-bar item,
/// its popup and the window, like ToolStats.qml in the Omarchy plugin.
@MainActor
final class StatsModel: ObservableObject {
    static let shared = StatsModel()

    @Published private(set) var stats: Stats?
    @Published private(set) var loading = false
    @Published private(set) var failed = false

    var total: Int { stats?.total ?? 0 }
    var agents: [AgentStats] { stats?.agents ?? [] }
    var maxAgentTotal: Int { agents.map(\.total).max() ?? 0 }
    var updatedText: String { stats.map { "Updated " + Fmt.time(ms: $0.generatedAt) } ?? "" }

    private var timer: Timer?
    private var refreshPending = false

    /// Reading the logs takes about 100 ms: every five minutes keeps the
    /// menu-bar count fresh without the app doing anything noticeable.
    func start() {
        refresh()
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 5 * 60, repeats: true) { _ in
            Task { @MainActor in StatsModel.shared.refresh() }
        }
    }

    /// A refresh asked for while one runs happens once it finishes, so a
    /// change (a rule applied) is never left out.
    func refresh() {
        guard !loading else {
            refreshPending = true
            return
        }
        loading = true
        Task {
            let result = await Scripts.collect()
            if !result.stderr.isEmpty {
                NSLog("Tool Calls: collect.py: %@", String(result.stderr.prefix(500)))
            }
            do {
                stats = try Stats.parse(Data(result.stdout.utf8))
                failed = false
            } catch {
                NSLog("Tool Calls: could not read collector output: %@", "\(error)")
                failed = true
            }
            loading = false
            if refreshPending {
                refreshPending = false
                refresh()
            }
        }
    }
}

/// agent-guard: everything the guard panel changes goes through apply.py,
/// rule writing through translate.py in the private venv. Mirrors Guard.qml.
@MainActor
final class GuardModel: ObservableObject {
    static let shared = GuardModel()

    @Published private(set) var status: GuardStatus?
    @Published var error = ""
    @Published private(set) var actionRunning = false
    @Published private(set) var keyRunning = false
    @Published private(set) var translating = false
    @Published var describeText = ""
    @Published var keyText = ""
    @Published var editingKey = false

    private var statusRunning = false
    private var statusPending = false

    var busy: Bool { actionRunning || keyRunning || translating }
    var enabled: Bool { status?.enabled ?? false }
    var venvReady: Bool { status?.venvReady ?? false }

    var stateText: String {
        guard let status = status else { return "" }
        guard let policy = status.policy else { return "Off · describe what agents should stay away from" }
        guard status.enabled else { return "Off · rules kept, nothing enforced" }
        let hooked = [status.hookClaude ? "Claude Code" : nil, status.hookCodex ? "Codex" : nil]
            .compactMap { $0 }.joined(separator: ", ")
        let rules = Fmt.plural(policy.rules.count, "On · %1 rule", "On · %1 rules")
        return hooked.isEmpty ? rules : rules + " · hooked into " + hooked
    }

    func refresh() {
        guard !statusRunning else {
            statusPending = true
            return
        }
        statusRunning = true
        Task {
            let result = await Scripts.apply(["status"])
            if let message = result.errorMessage {
                error = message
            } else if let object = result.object {
                status = GuardStatus.parse(object)
            }
            statusRunning = false
            if statusPending {
                statusPending = false
                refresh()
            }
        }
    }

    /// apply | on | off | discard | remove-rule <id> | setup
    func run(_ arguments: [String]) {
        guard !actionRunning else { return }
        error = ""
        actionRunning = true
        Task {
            let result = await Scripts.apply(arguments)
            if let message = result.errorMessage { error = message }
            actionRunning = false
            refresh()
            // The live policy may have changed the agents' permissions.
            StatsModel.shared.refresh()
        }
    }

    func translate() {
        let description = describeText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !translating, !description.isEmpty else { return }
        error = ""
        translating = true
        Task {
            let result = await Scripts.translate(description: description)
            if let message = result.errorMessage {
                error = message
            } else {
                describeText = ""
            }
            translating = false
            refresh()
        }
    }

    /// An empty key removes the saved one.
    func saveKey(_ key: String) {
        guard !keyRunning else { return }
        error = ""
        keyRunning = true
        Task {
            let result = await Scripts.setKey(key.trimmingCharacters(in: .whitespacesAndNewlines))
            if let message = result.errorMessage {
                error = message
            } else {
                keyText = ""
                editingKey = false
            }
            keyRunning = false
            refresh()
        }
    }
}
