import SwiftUI
import ToolCallsCore

/// Every agent Deckard has seen: `collect.py --agents` every five seconds
/// while the Agents page or an agent's page shows.
@MainActor
final class AgentsModel: ObservableObject {
    static let shared = AgentsModel()

    @Published private(set) var agents: [SwarmNode] = []
    @Published private(set) var loaded = false
    @Published private(set) var failed = false
    @Published var hours = 24 { didSet { refresh() } }
    @Published var agentFilter = "all"     // all | claude | codex
    @Published var kindFilter = "all"      // all | session | subagent | run

    private var running = false
    private var timer: Timer?

    func setActive(_ active: Bool) {
        timer?.invalidate()
        timer = nil
        guard active else { return }
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { _ in
            Task { @MainActor in AgentsModel.shared.refresh() }
        }
    }

    func refresh() {
        guard !running else { return }
        running = true
        let hours = self.hours
        Task {
            let result = await Scripts.agents(hours: hours)
            running = false
            guard hours == self.hours else { return }
            guard let object = result.object else {
                failed = true
                return
            }
            failed = false
            loaded = true
            let next = AgentList.parse(object)
            if next != agents { agents = next }
        }
    }

    /// The table's rows: grouped under their sessions when showing every
    /// kind, a flat list when filtered to one.
    var rows: [(node: SwarmNode, depth: Int)] {
        let picked = agents.filter { (agentFilter == "all" || $0.agent == agentFilter) && (kindFilter == "all" || $0.kind == kindFilter) }
        if kindFilter == "all" { return AgentList.grouped(picked) }
        return picked.sorted { $0.lastTs > $1.lastTs }.map { (node: $0, depth: 0) }
    }

    func agent(_ id: String) -> SwarmNode? { agents.first { $0.id == id } }
}

enum Ago {
    /// "just now", "5 min ago", "3 hours ago", "2 days ago".
    static func text(_ ms: Int64, now: Date) -> String {
        guard ms > 0 else { return "—" }
        let seconds = max(0, Int(now.timeIntervalSince1970) - Int(ms / 1000))
        if seconds < 60 { return "just now" }
        let minutes = seconds / 60
        if minutes < 60 { return "\(minutes) min ago" }
        let hours = minutes / 60
        if hours < 48 { return Fmt.plural(hours, "%1 hour ago", "%1 hours ago") }
        return Fmt.plural(hours / 24, "%1 day ago", "%1 days ago")
    }
}

func agentStatus(_ node: SwarmNode) -> String {
    node.active ? "Working" : node.finished ? "Finished" : "Idle"
}

struct AgentsPage: View {
    @EnvironmentObject private var model: AgentsModel
    @EnvironmentObject private var window: WindowModel

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top) {
                TitleBlock(title: "Agents",
                           subtitle: model.failed && !model.loaded
                               ? "Couldn't read the agents' logs."
                               : "Every agent Deckard has seen: Claude Code and Codex sessions, the subagents they started, and runs of one agent by another. Click one to see what it did.")
                Spacer()
                Picker("", selection: $model.hours) {
                    Text(verbatim: "24 hours").tag(24)
                    Text(verbatim: "7 days").tag(168)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 180)
            }
            HStack(spacing: 12) {
                Picker("", selection: $model.agentFilter) {
                    Text(verbatim: "All agents").tag("all")
                    Text(verbatim: "Claude Code").tag("claude")
                    Text(verbatim: "Codex").tag("codex")
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .frame(width: 150)
                Picker("", selection: $model.kindFilter) {
                    Text(verbatim: "All").tag("all")
                    Text(verbatim: "Sessions").tag("session")
                    Text(verbatim: "Subagents").tag("subagent")
                    Text(verbatim: "Runs").tag("run")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 320)
                Spacer()
            }
            // "Last action" counts up while the page is open.
            TimelineView(.periodic(from: .now, by: 15)) { timeline in
                VStack(spacing: 0) {
                    TableHeader(columns: [("Agent", nil), ("Type", 100), ("Tool calls", 80), ("Status", 80), ("Last action", 110)])
                    let rows = model.rows
                    if rows.isEmpty && model.loaded {
                        Divider()
                        Text(verbatim: model.agents.isEmpty ? "No agents ran in this time." : "No agents match these filters.")
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(12)
                    }
                    ForEach(rows, id: \.node.id) { row in
                        Divider()
                        AgentRow(node: row.node, depth: row.depth, now: timeline.date)
                            .onTapGesture { window.openAgent(row.node.id) }
                    }
                }
                .card(padding: 0)
            }
        }
    }
}

struct AgentRow: View {
    let node: SwarmNode
    let depth: Int
    let now: Date
    @State private var hovering = false

    private var secondLine: String {
        node.kind == "session" ? node.detail : kindName(node.kind) + (node.detail.isEmpty ? "" : " · " + node.detail)
    }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Circle().fill(Theme.agentColor(node.agent)).frame(width: 8, height: 8)
                    .opacity(node.active ? 1 : 0.55)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: node.label).font(.callout.weight(node.kind == "session" ? .semibold : .regular)).lineLimit(1)
                    if !secondLine.isEmpty {
                        Text(verbatim: secondLine).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }
            .padding(.leading, CGFloat(depth) * 14)
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(verbatim: Words.agentName(node.agent)).font(.callout).lineLimit(1).frame(width: 100, alignment: .leading)
            Text(verbatim: Fmt.number(node.calls)).font(.callout).monospacedDigit().frame(width: 80, alignment: .trailing)
            Text(verbatim: agentStatus(node))
                .font(.callout)
                .foregroundStyle(node.active ? Color.accentColor : Color.secondary)
                .frame(width: 80, alignment: .leading)
            Text(verbatim: Ago.text(node.lastTs, now: now)).font(.callout).lineLimit(1).frame(width: 110, alignment: .leading)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Color.primary.opacity(hovering ? 0.04 : 0))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
    }
}

/// One agent: what it is at the top, then its own tool calls, live.
struct AgentPage: View {
    @EnvironmentObject private var model: AgentsModel
    @EnvironmentObject private var window: WindowModel
    @ObservedObject private var calls = LiveModel.agentCalls

    private var node: SwarmNode {
        model.agent(window.agentId) ?? SwarmNode(id: window.agentId, agent: "other", label: "This agent")
    }

    var body: some View {
        let node = self.node
        let parent = node.parent.isEmpty ? nil : model.agent(node.parent)
        let children = model.agents.filter { $0.parent == node.id }.sorted { $0.firstTs < $1.firstTs }
        VStack(alignment: .leading, spacing: 16) {
            Button {
                window.open(.agents)
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: "chevron.left")
                    Text(verbatim: "Agents")
                }
                .font(.callout)
            }
            .buttonStyle(.link)

            TimelineView(.periodic(from: .now, by: 15)) { timeline in
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 10) {
                        Circle().fill(Theme.agentColor(node.agent)).frame(width: 12, height: 12)
                        Text(verbatim: node.label).font(.title2.bold()).lineLimit(1)
                        Spacer()
                        Text(verbatim: agentStatus(node))
                            .foregroundStyle(node.active ? Color.accentColor : Color.secondary)
                            .fontWeight(node.active ? .semibold : .regular)
                    }
                    Text(verbatim: Words.agentName(node.agent) + " " + kindName(node.kind).lowercased()
                         + (node.detail.isEmpty ? "" : " · " + node.detail))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
                        GridRow {
                            fact("Last action", Ago.text(node.lastTs, now: timeline.date))
                            fact("First seen", node.firstTs > 0 ? Fmt.pattern("EEE d MMM HH:mm", ms: node.firstTs) : "—")
                            fact("Tool calls", Fmt.number(node.calls))
                            fact("Messages", Fmt.number(node.messages))
                        }
                        GridRow {
                            if !node.model.isEmpty { fact("Model", node.model) }
                            if !node.project.isEmpty { fact("Project", node.project).gridCellColumns(2) }
                            if let parent = parent {
                                VStack(alignment: .leading, spacing: 2) {
                                    label("Started by")
                                    Button(parent.label) { window.openAgent(parent.id) }.buttonStyle(.link)
                                }
                            }
                        }
                    }
                    .padding(.top, 4)
                    if !children.isEmpty {
                        label(Fmt.plural(children.count, "Started %1 agent", "Started %1 agents"))
                        FlowChips(nodes: Array(children.prefix(40))) { window.openAgent($0) }
                    }
                }
                .card()
            }

            HStack(spacing: 12) {
                Text(verbatim: "Its tool calls").font(.headline)
                LiveIndicator(paused: calls.paused)
                Spacer()
                Picker("", selection: $calls.guardedOnly) {
                    Text(verbatim: "All").tag(false)
                    Text(verbatim: "Guarded").tag(true)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 160)
                Button {
                    calls.paused.toggle()
                } label: {
                    Label(calls.paused ? "Resume" : "Pause", systemImage: calls.paused ? "play.fill" : "pause.fill")
                }
            }
            CallTable(rows: calls.rows, fresh: calls.fresh,
                      emptyText: node.kind == "run" ? "This run left no log of its own, so its tool calls can't be shown."
                          : calls.calls.isEmpty ? "No tool calls from this agent in the last 30 days." : "No tool calls match these filters.",
                      showAgent: false)
        }
    }

    private func label(_ text: String) -> some View {
        Text(verbatim: text.uppercased()).font(.caption2.bold()).kerning(0.5).foregroundStyle(.secondary)
    }

    private func fact(_ title: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            label(title)
            Text(verbatim: value).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// The agents another one started, as chips that open their pages.
struct FlowChips: View {
    let nodes: [SwarmNode]
    let open: (String) -> Void

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), alignment: .leading)], alignment: .leading, spacing: 6) {
            ForEach(nodes) { node in
                Button {
                    open(node.id)
                } label: {
                    HStack(spacing: 6) {
                        Circle().fill(Theme.agentColor(node.agent)).frame(width: 7, height: 7).opacity(node.active ? 1 : 0.55)
                        Text(verbatim: node.label).font(.caption).lineLimit(1)
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Capsule().fill(Color.primary.opacity(0.05)))
                    .overlay(Capsule().stroke(Color.primary.opacity(0.12)))
                }
                .buttonStyle(.plain)
            }
        }
    }
}
