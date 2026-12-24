import SwiftUI
import ToolCallsCore

/// The agents Deckard has seen and which are running: `collect.py --agents`
/// every five seconds while the Agents page or a harness's page shows.
@MainActor
final class AgentsModel: ObservableObject {
    static let shared = AgentsModel()

    @Published private(set) var agents: [SwarmNode] = []
    @Published private(set) var loaded = false
    @Published private(set) var failed = false
    @Published var hours = 24 { didSet { refresh() } }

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

    /// The other agents with a row there, by id.
    var listed: [String] {
        GovernedAgent.listed(GuardModel.shared.status?.agents ?? [:], found: DiscoverModel.shared.result?.agents ?? [])
    }

    /// One row per harness, those with running instances first.
    var harnesses: [Harness] {
        // Ones with nothing to sort by: Claude Code, Codex, then the others by id.
        (["claude", "codex"] + listed).enumerated().map { ($0.offset, Harness(id: $0.element, agents: agents)) }
            .sorted { ($0.1.running, $0.1.lastTs, -$0.0) > ($1.1.running, $1.1.lastTs, -$1.0) }
            .map { $0.1 }
    }

    func agent(_ id: String) -> SwarmNode? { agents.first { $0.id == id } }
}

/// A harness's name: other agents' come from guard/agents.json.
@MainActor
func harnessName(_ id: String) -> String {
    GuardModel.shared.status?.agents[id]?.name ?? Words.agentName(id)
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
    node.active ? "Working" : node.running ? "Idle" : node.kind == "session" ? "Closed" : "Finished"
}

/// Other agents installed on this Mac, from `discover.py` (ai-detection-spec).
/// It scans only when asked; the last result is read when the page first opens.
@MainActor
final class DiscoverModel: ObservableObject {
    static let shared = DiscoverModel()

    @Published private(set) var result: Discovery?
    @Published private(set) var scanning = false
    /// Why the last scan failed, or "".
    @Published private(set) var failure = ""
    private var asked = false

    func loadLast() {
        guard !asked else { return }
        asked = true
        Task {
            guard let last = await Scripts.discover(last: true).object.flatMap(Discovery.parse) else { return }
            if result == nil { result = last }
        }
    }

    func scan() {
        guard !scanning else { return }
        scanning = true
        Task {
            let answer = await Scripts.discover().object
            let found = answer.flatMap(Discovery.parse)
            scanning = false
            failure = found == nil ? Discovery.failure(answer) : ""
            if let found = found { result = found }
        }
    }
}

/// The coding agents Deckard watches, one row each, with how many instances
/// are running now. Below them, the other agents a scan found.
struct AgentsPage: View {
    @EnvironmentObject private var model: AgentsModel
    @EnvironmentObject private var window: WindowModel
    @ObservedObject private var guardModel = GuardModel.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top) {
                TitleBlock(title: "Agents",
                           subtitle: model.failed && !model.loaded
                               ? "Couldn't read the agents' logs."
                               : "The coding agents Deckard watches and how many of each are running now. Click one to see its instances and what they did.")
                Spacer()
                Picker("", selection: $model.hours) {
                    Text(verbatim: "24 hours").tag(24)
                    Text(verbatim: "7 days").tag(168)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 180)
            }
            // "Last action" counts up while the page is open.
            TimelineView(.periodic(from: .now, by: 15)) { timeline in
                VStack(spacing: 0) {
                    TableHeader(columns: [("Agent", nil), ("Running", 80), ("Sessions", 80), ("Tool calls", 80), ("Last action", 110)])
                    ForEach(model.loaded ? model.harnesses : []) { harness in
                        Divider()
                        HarnessRow(harness: harness, name: harnessName(harness.id),
                                   entry: guardModel.status?.agents[harness.id], now: timeline.date)
                            .onTapGesture { window.openAgent(harness.id) }
                    }
                }
                .card(padding: 0)
            }
            FoundAgents(listed: model.listed)
        }
        .onAppear {
            DiscoverModel.shared.loadLast()
            guardModel.refresh()
        }
    }
}

/// What the last scan found that isn't in the main table: one row per agent,
/// with a button to put the guard in it, which moves it there. A row opens to show what gave the agent away.
/// With no agents to list, the Discover agents button stands in the section's place.
struct FoundAgents: View {
    /// Ids that have a row in the main table instead.
    let listed: [String]
    @ObservedObject private var discover = DiscoverModel.shared
    @ObservedObject private var guardModel = GuardModel.shared
    @State private var openId = ""

    private var result: Discovery? { discover.result }
    private var governed: [String: GovernedAgent] { guardModel.status?.agents ?? [:] }
    private var agents: [FoundAgent] {
        (result?.agents ?? []).filter { !listed.contains($0.id) }
    }

    var body: some View {
        if agents.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                discoverButton
                errors
                if let result = result {
                    TimelineView(.periodic(from: .now, by: 15)) { timeline in
                        note((result.gaps.isEmpty ? "No other known agents found. "
                              : "No other known agents found in the places that could be checked. ")
                             + lookedFor(result, now: timeline.date))
                    }
                    gaps(result)
                }
            }
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text(verbatim: "Also on this machine").font(.headline)
                    Spacer()
                    discoverButton
                }
                if let result = result {
                    TimelineView(.periodic(from: .now, by: 15)) { timeline in
                        note(lookedFor(result, now: timeline.date) + " Govern one to check its tool calls against your rules.")
                    }
                    .padding(.top, 2)
                    .padding(.bottom, 8)
                }
                errors.padding(.bottom, 8)
                ForEach(agents) { agent in
                    Divider()
                    row(agent)
                    if openId == agent.id { evidence(agent) }
                }
                if let result = result { gaps(result).padding(.top, 8) }
            }
            .card()
        }
    }

    private var discoverButton: some View {
        Button { discover.scan() } label: {
            Label(discover.scanning ? "Scanning…" : "Discover agents", systemImage: "arrow.clockwise")
        }
        .disabled(discover.scanning)
        .help("Look for other AI agents installed on this Mac")
    }

    /// Why the last scan or the last change to the guard failed.
    private var errors: some View {
        ForEach([discover.failure, guardModel.error].filter { !$0.isEmpty }, id: \.self) { error in
            Text(verbatim: error).font(.callout).foregroundColor(.red).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func lookedFor(_ result: Discovery, now: Date) -> String {
        "Looked for \(Fmt.number(result.known)) known agents with ai-detection-spec \(result.specVersion), \(Ago.text(result.scannedAt, now: now))."
    }

    @ViewBuilder private func gaps(_ result: Discovery) -> some View {
        if !result.gaps.isEmpty {
            note("Couldn't check: " + result.gaps.joined(separator: ", ") + ".")
        }
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text).font(.callout).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func row(_ agent: FoundAgent) -> some View {
        HStack(spacing: 10) {
            Circle().fill(agent.running ? Color.accentColor : Color.secondary).frame(width: 8, height: 8)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: agent.name).fontWeight(.semibold)
                Text(verbatim: agent.version.isEmpty ? agent.type : agent.type + " · " + agent.version)
                    .font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if agent.isNew { Chip(text: "NEW", color: .accentColor) }
            Text(verbatim: agent.status).foregroundColor(agent.running ? .accentColor : .secondary)
            governing(agent).frame(width: 150, alignment: .trailing)
        }
        .padding(.vertical, 8)
        .contentShape(Rectangle())
        .onTapGesture { openId = openId == agent.id ? "" : agent.id }
    }

    /// A Govern button where the guard can go in, else where things stand.
    @ViewBuilder private func governing(_ agent: FoundAgent) -> some View {
        let entry = governed[agent.id]
        if entry?.state == "off" && entry?.through == false {
            Button("Govern") { guardModel.run(GuardCommand.govern(agent.id)) }
                .disabled(guardModel.busy)
                .help("Check this agent's tool calls against your rules before they run")
        } else if guardModel.status != nil {
            Text(verbatim: GovernedAgent.label(entry))
                .foregroundColor(entry?.state == "through" ? .accentColor : .secondary)
        }
    }

    private func evidence(_ agent: FoundAgent) -> some View {
        let entry = governed[agent.id]
        return VStack(alignment: .leading, spacing: 4) {
            note(GovernedAgent.about(entry))
            if let entry = entry {
                if !entry.canAsk { note("This agent can't stop to ask you, so rules set to ask block instead.") }
                if !entry.step.isEmpty && entry.state == "off" { note("To finish: " + entry.step) }
                if !entry.note.isEmpty { note(entry.note) }
            }
            if agent.traceOnly { note("Only its settings folder was found, so it may have been removed.") }
            ForEach(Array(agent.evidence.enumerated()), id: \.offset) { _, item in note(item.text) }
        }
        .padding(.leading, 18)
        .padding(.bottom, 10)
    }
}

struct HarnessRow: View {
    let harness: Harness
    let name: String
    /// How the guard is in it; nil until that's known.
    let entry: GovernedAgent?
    let now: Date
    @ObservedObject private var guardModel = GuardModel.shared
    @State private var hovering = false

    private var note: (text: String, alert: Bool)? { entry?.rowNote(harness) }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Circle().fill(Theme.agentColor(harness.id)).frame(width: 8, height: 8)
                    .opacity(harness.running > 0 ? 1 : 0.4)
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: name).fontWeight(.semibold)
                    Text(verbatim: note?.text ?? (harness.running == 0 ? "Not running"
                         : "\(Fmt.number(harness.working)) working · \(Fmt.number(harness.running - harness.working)) idle"))
                        .font(.caption)
                        .foregroundColor(note?.alert == true ? .red : .secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(verbatim: Fmt.number(harness.running))
                .fontWeight(.semibold)
                .foregroundColor(harness.running > 0 ? .accentColor : .secondary)
                .frame(width: 80, alignment: .leading)
            Text(verbatim: Fmt.number(harness.instances)).frame(width: 80, alignment: .leading)
            Text(verbatim: Fmt.number(harness.calls)).frame(width: 80, alignment: .leading)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: Ago.text(harness.lastTs, now: now)).lineLimit(1)
                // An agent that runs Claude Code's or Codex's hooks has nothing of its own to take out.
                if let entry = entry, !entry.through {
                    Button(entry.state == "off" ? "Govern" : "Stop governing") {
                        guardModel.run(entry.state == "off" ? GuardCommand.govern(entry.id) : GuardCommand.ungovern(entry.id))
                    }
                    .buttonStyle(.link)
                    .font(.caption)
                    .disabled(guardModel.busy)
                }
            }
            .frame(width: 110, alignment: .leading)
        }
        .monospacedDigit()
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(Color.primary.opacity(hovering ? 0.04 : 0))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
    }
}

/// One harness: its totals, its instances (the running ones, or every one in
/// the window), then its tool calls, live. Picking an instance shows more
/// about it and keeps only its calls in the table.
struct HarnessPage: View {
    @EnvironmentObject private var model: AgentsModel
    @EnvironmentObject private var window: WindowModel
    @ObservedObject private var calls = LiveModel.agentCalls
    @ObservedObject private var guardModel = GuardModel.shared
    @State private var runningOnly = true

    private var mine: [SwarmNode] { model.agents.filter { $0.agent == window.harnessId } }

    /// The picked one stays listed even when it isn't running.
    private var instances: [(node: SwarmNode, depth: Int)] {
        AgentList.grouped(mine.filter { !runningOnly || $0.running || $0.id == window.instanceId })
    }

    /// "running", or the hours to list instances from.
    private var scope: Binding<String> {
        Binding(get: { runningOnly ? "running" : String(model.hours) },
                set: { value in
                    runningOnly = value == "running"
                    if let hours = Int(value), hours != model.hours { model.hours = hours }
                })
    }

    private var emptyText: String {
        if !calls.loaded { return "" }
        if model.agent(window.instanceId)?.kind == "run" {
            return "This run left no log of its own, so its tool calls can't be shown."
        }
        return calls.calls.isEmpty ? "No tool calls in the last 30 days." : "No tool calls match these filters."
    }

    var body: some View {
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
                VStack(alignment: .leading, spacing: 16) {
                    summary(now: timeline.date)
                    if let entry = guardModel.status?.agents[window.harnessId] { governing(entry) }
                    HStack {
                        Text(verbatim: "Instances").font(.headline)
                        Spacer()
                        Picker("", selection: scope) {
                            Text(verbatim: "Running").tag("running")
                            Text(verbatim: "24 hours").tag("24")
                            Text(verbatim: "7 days").tag("168")
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .frame(width: 260)
                    }
                    instanceTable(now: timeline.date)
                }
            }

            HStack(spacing: 12) {
                Text(verbatim: "Tool calls").font(.headline)
                LiveIndicator(paused: calls.paused)
                Spacer()
                Picker("", selection: Binding(get: { window.instanceId }, set: { window.pick($0) })) {
                    Text(verbatim: "All instances").tag("")
                    ForEach(instances, id: \.node.id) { item in
                        Text(verbatim: optionText(item.node)).tag(item.node.id)
                    }
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .frame(width: 220)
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
            CallTable(rows: calls.rows, fresh: calls.fresh, emptyText: emptyText,
                      showAgent: window.instanceId.isEmpty,
                      names: Dictionary(mine.map { ($0.id, $0.label) }, uniquingKeysWith: { first, _ in first }))
        }
    }

    /// Tells apart instances that share a folder name.
    private func optionText(_ node: SwarmNode) -> String {
        if !node.detail.isEmpty { return node.label + " · " + String(node.detail.prefix(40)) }
        return node.kind == "session" ? node.label + " · " + Fmt.pattern("EEE HH:mm", ms: node.firstTs) : node.label
    }

    private func summary(now: Date) -> some View {
        let harness = Harness(id: window.harnessId, agents: model.agents)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Circle().fill(Theme.agentColor(harness.id)).frame(width: 12, height: 12)
                Text(verbatim: harnessName(harness.id)).font(.title2.bold())
                Spacer()
                Text(verbatim: harness.running > 0 ? "\(Fmt.number(harness.running)) running" : "Not running")
                    .fontWeight(harness.running > 0 ? .semibold : .regular)
                    .foregroundColor(harness.running > 0 ? .accentColor : .secondary)
            }
            HStack(alignment: .top, spacing: 16) {
                AgentFact(title: "Last action", value: Ago.text(harness.lastTs, now: now))
                AgentFact(title: "Working now", value: Fmt.number(harness.working))
                AgentFact(title: "Sessions", value: Fmt.number(harness.instances))
                AgentFact(title: "Subagents", value: Fmt.number(harness.subagents))
                AgentFact(title: "Tool calls", value: Fmt.number(harness.calls))
            }
        }
        .card()
    }

    /// How the guard is in this agent, and the buttons to change that.
    private func governing(_ entry: GovernedAgent) -> some View {
        let quiet = Harness(id: entry.id, agents: model.agents).calls == 0
        return VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: GovernedAgent.about(entry))
            Group {
                if !entry.step.isEmpty && !["broken", "off"].contains(entry.state) && (quiet || entry.state == "unfinished") {
                    Text(verbatim: "To finish: " + entry.step)
                }
                if !entry.canAsk { Text(verbatim: "This agent can't stop to ask you, so rules set to ask block instead.") }
                if !entry.note.isEmpty { Text(verbatim: entry.note) }
            }
            .foregroundStyle(.secondary)
            if !guardModel.error.isEmpty { Text(verbatim: guardModel.error).foregroundColor(.red).textSelection(.enabled) }
            if !entry.through {
                HStack {
                    if ["broken", "off"].contains(entry.state) {
                        Button(entry.state == "off" ? "Govern" : "Install again") { guardModel.run(GuardCommand.govern(entry.id)) }
                    }
                    if entry.state != "off" {
                        Button("Stop governing") {
                            guardModel.run(GuardCommand.ungovern(entry.id))
                            if !entry.always { window.open(.agents) }
                        }
                    }
                }
                .disabled(guardModel.busy)
            }
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
    }

    private func instanceTable(now: Date) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: [("Instance", nil), ("Tool calls", 80), ("Status", 80), ("Last action", 110)])
            if instances.isEmpty && model.loaded {
                Divider()
                Text(verbatim: runningOnly
                     ? "No \(harnessName(window.harnessId)) instance is running. Pick 24 hours or 7 days to see earlier ones."
                     : "None ran in this time.")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
            ForEach(instances, id: \.node.id) { item in
                Divider()
                InstanceRow(node: item.node, depth: item.depth, picked: item.node.id == window.instanceId, now: now)
            }
        }
        .card(padding: 0)
    }
}

struct InstanceRow: View {
    @EnvironmentObject private var model: AgentsModel
    @EnvironmentObject private var window: WindowModel
    let node: SwarmNode
    let depth: Int
    let picked: Bool
    let now: Date
    @State private var hovering = false

    private var secondLine: String {
        node.kind == "session" ? node.detail : kindName(node.kind) + (node.detail.isEmpty ? "" : " · " + node.detail)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Circle().fill(Theme.agentColor(node.agent)).frame(width: 8, height: 8)
                        .opacity(node.running ? 1 : 0.4)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(verbatim: node.label).fontWeight(node.kind == "session" ? .semibold : .regular).lineLimit(1)
                        if !secondLine.isEmpty {
                            Text(verbatim: secondLine).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                }
                .padding(.leading, CGFloat(depth) * 14)
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(verbatim: Fmt.number(node.calls)).monospacedDigit().frame(width: 80, alignment: .leading)
                Text(verbatim: agentStatus(node))
                    .foregroundColor(node.active ? .accentColor : .secondary)
                    .frame(width: 80, alignment: .leading)
                Text(verbatim: Ago.text(node.lastTs, now: now)).lineLimit(1).frame(width: 110, alignment: .leading)
            }
            .font(.callout)
            .contentShape(Rectangle())
            .onTapGesture { window.pick(picked ? "" : node.id) }
            if picked {
                HStack(alignment: .top, spacing: 16) {
                    if !node.project.isEmpty { AgentFact(title: "Project", value: node.project) }
                    if !node.model.isEmpty { AgentFact(title: "Model", value: node.model) }
                    AgentFact(title: "First seen", value: node.firstTs > 0 ? Fmt.pattern("EEE d MMM HH:mm", ms: node.firstTs) : "—")
                    AgentFact(title: "Messages", value: Fmt.number(node.messages))
                    if let parent = model.agent(node.parent) {
                        AgentFact(title: "Started by", value: parent.label + " · " + Words.agentName(parent.agent)) {
                            window.openAgent(parent.id)
                        }
                    }
                }
                .padding(.leading, CGFloat(depth) * 14 + 16)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(picked ? Color.accentColor.opacity(0.1) : Color.primary.opacity(hovering ? 0.04 : 0))
        .onHover { hovering = $0 }
    }
}

/// A small labelled value; with an action, a link.
struct AgentFact: View {
    let title: String
    let value: String
    var action: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: title.uppercased()).font(.caption2.bold()).kerning(0.5).foregroundStyle(.secondary)
            if let action = action {
                Button(action: action) { Text(verbatim: value).font(.callout) }.buttonStyle(.link)
            } else {
                Text(verbatim: value).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
