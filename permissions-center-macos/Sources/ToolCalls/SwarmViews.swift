import SwiftUI
import ToolCallsCore

/// The swarm: `collect.py --swarm` every three seconds while the Swarm page
/// shows, and the dots to send along lines for messages that arrived since.
@MainActor
final class SwarmModel: ObservableObject {
    static let shared = SwarmModel()

    struct Pulse: Equatable {
        let edge: String           // SwarmEdge.id
        let outward: Bool          // from the edge's `from` to its `to`
        let sender: String
        let start: Date
    }

    @Published private(set) var graph = SwarmGraph.empty
    @Published private(set) var loaded = false
    @Published private(set) var failed = false
    @Published private(set) var pulses: [Pulse] = []
    @Published var selected: String?
    @Published var minutes = 60 { didSet { seen = []; primed = false; refresh() } }

    static let pulseDuration: TimeInterval = 1.4

    private var active = false
    private var running = false
    private var timer: Timer?
    private var seen: Set<String> = []
    private var primed = false

    func setActive(_ active: Bool) {
        self.active = active
        timer?.invalidate()
        timer = nil
        guard active else { return }
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { _ in
            Task { @MainActor in SwarmModel.shared.refresh() }
        }
    }

    func refresh() {
        guard !running else { return }
        running = true
        let minutes = self.minutes
        Task {
            let result = await Scripts.swarm(minutes: minutes)
            running = false
            guard minutes == self.minutes else { return }
            guard let object = result.object else {
                failed = true
                return
            }
            failed = false
            let next = SwarmGraph.parse(object)
            notePulses(next)
            loaded = true
            if next != graph { graph = next }
            if let selected = selected, !next.nodes.contains(where: { $0.id == selected }) { self.selected = nil }
        }
    }

    /// New messages each send a dot; nothing moves on the first load, and a
    /// burst is staggered so each dot shows.
    private func notePulses(_ next: SwarmGraph) {
        let now = Date()
        var fresh: [Pulse] = []
        for edge in next.edges {
            for event in edge.events {
                let key = "\(edge.id)\n\(event.ts)\n\(event.dir)"
                guard seen.insert(key).inserted, primed else { continue }
                let outward = event.dir == "out"
                fresh.append(Pulse(edge: edge.id, outward: outward, sender: outward ? edge.from : edge.to,
                                   start: now.addingTimeInterval(Double(fresh.count) * 0.25)))
            }
        }
        primed = true
        pulses = pulses.filter { now.timeIntervalSince($0.start) < Self.pulseDuration } + fresh.suffix(20)
    }

    func node(_ id: String?) -> SwarmNode? {
        guard let id = id else { return nil }
        return graph.nodes.first { $0.id == id }
    }
}

struct SwarmPage: View {
    @EnvironmentObject private var swarm: SwarmModel

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text(verbatim: "Swarm").font(.title2.bold())
                        LiveIndicator(paused: false)
                    }
                    Text(verbatim: swarm.failed && !swarm.loaded
                         ? "Couldn't read the agents' logs."
                         : "The sessions open now, the agents they started and the messages between them. Click an agent for details.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
                Picker("", selection: $swarm.minutes) {
                    Text(verbatim: "15 min").tag(15)
                    Text(verbatim: "1 hour").tag(60)
                    Text(verbatim: "6 hours").tag(360)
                    Text(verbatim: "24 hours").tag(1440)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 300)
            }
            HStack(alignment: .top, spacing: 16) {
                SwarmGraphView()
                    .card(padding: 8)
                SwarmPanel()
                    .frame(width: 280)
                    .card()
            }
            .frame(height: 620)
        }
    }
}

struct SwarmGraphView: View {
    @EnvironmentObject private var swarm: SwarmModel

    var body: some View {
        GeometryReader { geo in
            let layout = SwarmLayout.compute(swarm.graph.nodes, width: geo.size.width, height: geo.size.height)
            ZStack(alignment: .topLeading) {
                Color.clear
                    .contentShape(Rectangle())
                    .onTapGesture { swarm.selected = nil }
                if let soloTop = layout.soloTop {
                    Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 1)
                        .padding(.horizontal, 20)
                        .offset(y: soloTop - 6)
                    Text(verbatim: "WORKING ALONE")
                        .font(.caption2.bold()).kerning(0.5).foregroundStyle(.secondary)
                        .offset(x: 20, y: soloTop)
                }
                // Lines and dots: redrawn every frame while dots move.
                TimelineView(.animation(minimumInterval: 1.0 / 60, paused: swarm.pulses.isEmpty)) { timeline in
                    Canvas { context, _ in
                        draw(context, layout: layout, now: timeline.date)
                    }
                }
                .allowsHitTesting(false)
                ForEach(swarm.graph.nodes) { node in
                    if let point = layout.positions[node.id] {
                        SwarmNodeView(node: node, selected: swarm.selected == node.id)
                            .position(point)
                            .animation(.easeOut(duration: 0.26), value: point)
                            .onTapGesture { swarm.selected = swarm.selected == node.id ? nil : node.id }
                    }
                }
                if swarm.loaded && swarm.graph.nodes.isEmpty {
                    Text(verbatim: "No sessions are open right now.")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .clipped()
    }

    private func control(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: (a.x + b.x) / 2 - (b.y - a.y) * 0.18, y: (a.y + b.y) / 2 + (b.x - a.x) * 0.18)
    }

    private func draw(_ context: GraphicsContext, layout: SwarmLayout, now: Date) {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        var curves: [String: (CGPoint, CGPoint, CGPoint)] = [:]
        for edge in swarm.graph.edges {
            guard let a = layout.positions[edge.from], let b = layout.positions[edge.to] else { continue }
            let c = control(a, b)
            curves[edge.id] = (a, c, b)
            let recent = nowMs - (edge.events.last?.ts ?? 0) < 60_000
            let picked = swarm.selected == edge.from || swarm.selected == edge.to
            var path = Path()
            path.move(to: a)
            path.addQuadCurve(to: b, control: c)
            let tone = edge.kind == "run" ? Theme.agentColor("codex") : Color.primary
            context.stroke(path, with: .color(tone.opacity(picked ? 0.75 : recent ? 0.55 : 0.2)),
                           lineWidth: picked || recent ? 2.5 : 1.5)
        }
        for pulse in swarm.pulses {
            let t = now.timeIntervalSince(pulse.start) / SwarmModel.pulseDuration
            guard t >= 0, t <= 1, let (a, c, b) = curves[pulse.edge] else { continue }
            let eased = 1 - pow(1 - t, 3)
            let s = pulse.outward ? eased : 1 - eased
            let u = 1 - s
            let point = CGPoint(x: u * u * a.x + 2 * u * s * c.x + s * s * b.x,
                                y: u * u * a.y + 2 * u * s * c.y + s * s * b.y)
            let color = Theme.agentColor(swarm.node(pulse.sender)?.agent ?? "claude")
            let fade = t > 0.85 ? (1 - t) / 0.15 : 1
            context.fill(Path(ellipseIn: CGRect(x: point.x - 9, y: point.y - 9, width: 18, height: 18)),
                         with: .color(color.opacity(0.25 * fade)))
            context.fill(Path(ellipseIn: CGRect(x: point.x - 4, y: point.y - 4, width: 8, height: 8)),
                         with: .color(color.opacity(fade)))
        }
    }
}

struct SwarmNodeView: View {
    let node: SwarmNode
    let selected: Bool
    @State private var spread = false

    private var size: CGFloat { node.kind == "session" ? 38 : node.kind == "subagent" ? 28 : 24 }
    private var icon: String {
        node.kind == "run" ? "terminal" : node.kind == "subagent" ? "person.crop.circle" : "cpu"
    }

    var body: some View {
        let tone = Theme.agentColor(node.agent)
        VStack(spacing: 4) {
            ZStack {
                if node.active {
                    // Working: a ring that keeps spreading out.
                    Circle()
                        .stroke(tone, lineWidth: 2)
                        .scaleEffect(spread ? 1.9 : 1)
                        .opacity(spread ? 0 : 0.7)
                        .animation(.easeOut(duration: 1.6).repeatForever(autoreverses: false), value: spread)
                        .onAppear { spread = true }
                }
                Circle().fill(tone.opacity(node.active ? 0.35 : 0.16))
                Circle().stroke(selected ? Color.primary : tone.opacity(node.active ? 1 : 0.6), lineWidth: selected ? 3 : 2)
                Image(systemName: icon)
                    .font(.system(size: size * 0.42))
                    .foregroundColor(tone)
            }
            .frame(width: size, height: size)
            Text(verbatim: node.label)
                .font(.caption.weight(node.kind == "session" ? .semibold : .regular))
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 138)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(Capsule().fill(Color(nsColor: .windowBackgroundColor).opacity(0.9)))
                .overlay(Capsule().stroke(Color.primary.opacity(selected ? 0.5 : 0.15)))
        }
        // Centre the circle, not the circle and label, on the node's point.
        .offset(y: 12)       // half the label and its gap
        .contentShape(Rectangle())
        .help(node.detail.isEmpty ? node.label : node.detail)
    }
}

struct SwarmPanel: View {
    @EnvironmentObject private var swarm: SwarmModel

    var body: some View {
        ScrollView {
            if let node = swarm.node(swarm.selected) {
                SwarmNodeDetail(node: node)
            } else {
                SwarmSummary()
            }
        }
    }
}

private struct SectionTitle: View {
    let text: String
    var body: some View {
        Text(verbatim: text.uppercased())
            .font(.caption2.bold()).kerning(0.5).foregroundStyle(.secondary)
            .padding(.top, 8)
    }
}

struct SwarmSummary: View {
    @EnvironmentObject private var swarm: SwarmModel

    var body: some View {
        let nodes = swarm.graph.nodes, edges = swarm.graph.edges
        let count = { (kind: String) in nodes.filter { $0.kind == kind }.count }
        let sent = edges.reduce(0) { $0 + $1.events.filter { $0.dir == "out" }.count }
        let back = edges.reduce(0) { $0 + $1.events.filter { $0.dir == "back" }.count }
        let working = nodes.filter(\.active)
        let links = edges.sorted { $0.events.count > $1.events.count }.prefix(5)
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: "Summary").font(.headline)
            Text(verbatim: [Fmt.plural(count("session"), "%1 session", "%1 sessions"),
                            Fmt.plural(count("subagent"), "%1 subagent", "%1 subagents"),
                            Fmt.plural(count("run"), "%1 run", "%1 runs")].joined(separator: " · "))
                .font(.callout).foregroundStyle(.secondary)
            HStack(spacing: 8) {
                stat("arrow.up", sent, "Sent to an agent")
                stat("arrow.down", back, "Reported back")
            }
            .padding(.top, 4)

            SectionTitle(text: "Working now")
            if working.isEmpty {
                Text(verbatim: "No agent is working right now.").font(.callout).foregroundStyle(.secondary)
            }
            ForEach(working.prefix(8)) { node in
                Button {
                    swarm.selected = node.id
                } label: {
                    HStack(spacing: 8) {
                        Circle().fill(Theme.agentColor(node.agent)).frame(width: 7, height: 7)
                        Text(verbatim: node.label).font(.callout.bold()).lineLimit(1)
                        Spacer()
                        Text(verbatim: kindName(node.kind)).font(.caption).foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
            }

            SectionTitle(text: "Busiest links")
            if links.isEmpty {
                Text(verbatim: "No agent has messaged another in this time.").font(.callout).foregroundStyle(.secondary)
            }
            ForEach(Array(links)) { edge in
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: (swarm.node(edge.from)?.label ?? "") + "  ⇄  " + (swarm.node(edge.to)?.label ?? ""))
                        .font(.callout.bold()).lineLimit(1)
                    Text(verbatim: Fmt.plural(edge.events.count, "%1 message", "%1 messages"))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }

            SectionTitle(text: "Reading the graph")
            Text(verbatim: "A dot travels from the agent that sent a message to the one that got it, in the sender's colour. A spreading ring means the agent is working.")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 12) {
                legend("claude", "Claude Code")
                legend("codex", "Codex")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func stat(_ icon: String, _ value: Int, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Label(Fmt.number(value), systemImage: icon).font(.headline)
            Text(verbatim: label).font(.caption).foregroundStyle(.secondary).lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(8)
        .background(RoundedRectangle(cornerRadius: 5).fill(Color.accentColor.opacity(0.12)))
    }

    private func legend(_ agent: String, _ name: String) -> some View {
        HStack(spacing: 5) {
            Circle().fill(Theme.agentColor(agent)).frame(width: 8, height: 8)
            Text(verbatim: name).font(.caption)
        }
    }
}

func kindName(_ kind: String) -> String {
    switch kind {
    case "subagent": return "Subagent"
    case "run": return "Run"
    default: return "Session"
    }
}

struct SwarmNodeDetail: View {
    @EnvironmentObject private var swarm: SwarmModel
    @EnvironmentObject private var window: WindowModel
    let node: SwarmNode

    private struct Message: Identifiable {
        let id: String
        let ts: Int64
        let sent: Bool
        let peer: String
        let agent: String
        let text: String
    }

    private var messages: [Message] {
        var out: [Message] = []
        for edge in swarm.graph.edges where edge.from == node.id || edge.to == node.id {
            let peer = swarm.node(edge.from == node.id ? edge.to : edge.from)
            for (i, event) in edge.events.enumerated() {
                let sent = (edge.from == node.id) == (event.dir == "out")
                out.append(Message(id: "\(edge.id)\n\(i)", ts: event.ts, sent: sent, peer: peer?.label ?? "",
                                   agent: peer?.agent ?? "other", text: event.text))
            }
        }
        return Array(out.sorted { $0.ts > $1.ts }.prefix(40))
    }

    private var status: String {
        node.active ? "Working" : node.finished ? "Finished" : "Idle"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button {
                swarm.selected = nil
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: "chevron.left")
                    Text(verbatim: "Summary")
                }
                .font(.callout)
            }
            .buttonStyle(.link)
            HStack(spacing: 8) {
                Circle().fill(Theme.agentColor(node.agent)).frame(width: 10, height: 10)
                Text(verbatim: node.label).font(.headline).lineLimit(1)
            }
            .padding(.top, 6)
            Text(verbatim: Words.agentName(node.agent) + " · " + kindName(node.kind) + " · " + status)
                .font(.callout).foregroundStyle(.secondary)
            if !node.detail.isEmpty {
                Text(verbatim: node.detail).font(.callout).fixedSize(horizontal: false, vertical: true).padding(.top, 4)
            }
            Button("Open agent page") { window.openAgent(node.id) }
                .buttonStyle(.link)
                .padding(.top, 4)
            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 4) {
                if !node.model.isEmpty { row("Model", node.model) }
                if !node.project.isEmpty { row("Project", node.project) }
                row("First seen", Fmt.hms(node.firstTs))
                row("Last active", Fmt.hms(node.lastTs))
                row("Tool calls", Fmt.number(node.calls))
            }
            .padding(.top, 8)

            SectionTitle(text: "Messages")
            if messages.isEmpty {
                Text(verbatim: "No messages to or from this agent in this time.").font(.callout).foregroundStyle(.secondary)
            }
            ForEach(messages) { message in
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 6) {
                        Image(systemName: message.sent ? "arrow.up" : "arrow.down")
                            .foregroundColor(message.sent ? .accentColor : Theme.agentColor(message.agent))
                        Text(verbatim: (message.sent ? "To " : "From ") + message.peer).font(.callout.bold()).lineLimit(1)
                        Spacer()
                        Text(verbatim: Fmt.hms(message.ts)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    }
                    if !message.text.isEmpty {
                        Text(verbatim: message.text).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                    }
                }
                .padding(.top, 4)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func row(_ label: String, _ value: String) -> some View {
        GridRow {
            Text(verbatim: label).font(.caption).foregroundStyle(.secondary)
            Text(verbatim: value).font(.callout).textSelection(.enabled)
        }
    }
}
