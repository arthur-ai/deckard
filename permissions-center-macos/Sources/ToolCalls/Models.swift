import Foundation
import ToolCallsCore

/// Runs collect.py and holds its checked result. Shared by the menu-bar item,
/// its popup and the window, like ToolStats.qml in the Omarchy plugin. The
/// last 24 hours are always read (the popup and the rule hits use them); the
/// last 7 days only while the window shows them.
@MainActor
final class StatsModel: ObservableObject {
    static let shared = StatsModel()

    /// The last 24 hours.
    @Published private(set) var stats: Stats?
    /// The last 7 days, read while `hours` is 168.
    @Published private(set) var weekStats: Stats?
    @Published private(set) var loading = false
    @Published private(set) var failed = false
    /// The window's Activity span: 24 or 168.
    @Published var hours = 24 {
        didSet { if hours != oldValue { refresh() } }
    }

    var total: Int { stats?.total ?? 0 }
    var agents: [AgentStats] { stats?.agents ?? [] }
    var maxAgentTotal: Int { agents.map(\.total).max() ?? 0 }
    var updatedText: String { stats.map { "Updated " + Fmt.time(ms: $0.generatedAt) } ?? "" }

    /// What the window shows: the week while it's chosen and read, else the day.
    var current: Stats? {
        if hours == 168 { return weekStats }
        return stats
    }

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
        let wantWeek = hours == 168
        Task {
            let day = await Self.read(hours: 24)
            if let day = day { stats = day }
            failed = day == nil
            if wantWeek {
                if let week = await Self.read(hours: 168) {
                    weekStats = week
                } else {
                    failed = true
                }
            }
            loading = false
            if refreshPending {
                refreshPending = false
                refresh()
            }
        }
    }

    private static func read(hours: Int) async -> Stats? {
        let result = await Scripts.collect(hours: hours)
        if !result.stderr.isEmpty {
            NSLog("Tool Calls: collect.py: %@", String(result.stderr.prefix(500)))
        }
        do {
            return try Stats.parse(Data(result.stdout.utf8))
        } catch {
            NSLog("Tool Calls: could not read collector output: %@", "\(error)")
            return nil
        }
    }
}

/// The live tool-call table: `collect.py --live` every two seconds while the
/// Tool calls page is showing and not paused.
@MainActor
final class LiveModel: ObservableObject {
    static let shared = LiveModel()
    /// The calls on an agent's page.
    static let agentCalls = LiveModel()

    /// One agent's calls only (an id from `collect.py --agents`), or everyone's.
    var agent: String? {
        didSet {
            guard agent != oldValue else { return }
            calls = []; fresh = []; known = []; primed = false; guardedOnly = false; paused = false
            if active { refresh() }
        }
    }

    @Published private(set) var calls: [LiveCall] = []
    @Published private(set) var failed = false
    /// Calls that arrived since the previous refresh, to flash once.
    @Published private(set) var fresh: Set<String> = []
    @Published var paused = false { didSet { schedule() } }
    @Published var agentFilter = "all"     // all | claude | codex
    @Published var guardedOnly = false

    private var active = false
    private var running = false
    private var timer: Timer?
    private var known: Set<String> = []
    private var primed = false

    var rows: [LiveCall] {
        calls.filter { (agentFilter == "all" || $0.agent == agentFilter) && (!guardedOnly || $0.guardOutcome != nil) }
    }

    func setActive(_ active: Bool) {
        self.active = active
        schedule()
    }

    private func schedule() {
        timer?.invalidate()
        timer = nil
        guard active && !paused else { return }
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { _ in
            Task { @MainActor [weak self] in self?.refresh() }
        }
    }

    func refresh() {
        guard !running else { return }
        running = true
        Task {
            let agent = self.agent
            let result = await Scripts.live(agent: agent)
            guard agent == self.agent else {
                running = false
                return
            }
            running = false
            guard let object = result.object else {
                failed = true
                return
            }
            failed = false
            let next = LiveCall.parseList(object)
            guard next != calls else { return }
            let ids = Set(next.map(\.id))
            fresh = primed ? ids.subtracting(known) : []
            known.formUnion(ids)
            primed = true
            calls = next
        }
    }
}

/// The window's pages.
enum Page: Equatable {
    case live
    case activity
    case swarm
    case agents
    case agent
    case protected
    case guarded
}

/// Which page the window shows and, on the guarded-action page, the chosen
/// action and its detail from `collect.py --event`.
@MainActor
final class WindowModel: ObservableObject {
    static let shared = WindowModel()

    @Published var page: Page = .live
    /// Where the guarded-action page's Back goes.
    @Published private(set) var returnPage: Page = .activity
    /// The agent on the agent page.
    @Published private(set) var agentId = ""

    func openAgent(_ id: String) {
        agentId = String(id.prefix(200))
        LiveModel.agentCalls.agent = agentId
        open(.agent)
    }
    @Published var showAllPermissions = false
    @Published private(set) var selectedID: String?
    @Published private(set) var detail: EventDetail?
    @Published private(set) var detailLoading = false
    @Published private(set) var detailError = ""

    func open(_ page: Page, event: String? = nil) {
        if page == .guarded && self.page != .guarded {
            returnPage = [.live, .agent].contains(self.page) ? self.page : .activity
        }
        self.page = page
        LiveModel.shared.setActive(page == .live)
        LiveModel.agentCalls.setActive(page == .agent)
        AgentsModel.shared.setActive(page == .agents || page == .agent)
        SwarmModel.shared.setActive(page == .swarm)
        if page == .guarded {
            if let event = event {
                select(event)
            } else if selectedID == nil, let newest = StatsModel.shared.current?.guarded.first {
                select(newest.id)
            }
        }
    }

    /// Choose an action when none is chosen yet (the list loaded late).
    func selectNewestIfNone() {
        guard page == .guarded, selectedID == nil,
              let newest = StatsModel.shared.current?.guarded.first else { return }
        select(newest.id)
    }

    func select(_ id: String) {
        selectedID = id
        if detail?.event.id != id { detail = nil }
        detailError = ""
        detailLoading = true
        Task {
            let result = await Scripts.event(id: id)
            // A later choice wins over this one's late answer.
            guard selectedID == id else { return }
            if let object = result.object {
                do {
                    detail = try EventDetail.parse(object)
                } catch DetailError.message(let message) {
                    detail = nil
                    detailError = message
                } catch {
                    detail = nil
                    detailError = "Couldn't read this action's detail."
                }
            } else {
                detail = nil
                detailError = "Couldn't read this action's detail."
            }
            detailLoading = false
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
    var drafter: String { status?.drafter ?? "api" }
    var drafterReady: Bool { status?.drafterReady ?? false }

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

    var liveRules: [GuardRule] { status?.policy?.rules ?? [] }

    func removeRule(ids: [String]) { run(GuardCommand.removeRule(ids)) }
    func setProposalAction(ids: [String], action: String) { run(GuardCommand.proposalSet(ids, action: action)) }
    func keepRules(indexes: [Int]) { run(GuardCommand.proposalKeep(indexes)) }
    func setDrafter(_ name: String) { run(GuardCommand.setDrafter(name)) }
    func stagePolicy(_ id: String) { run(GuardCommand.stagePolicy(id)) }
    func removePolicy(_ id: String) { run(GuardCommand.removePolicy(id)) }

    /// apply | on | off | discard | setup, and the GuardCommand ones.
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
            let result = await Scripts.translate(description: description, drafter: drafter)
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
