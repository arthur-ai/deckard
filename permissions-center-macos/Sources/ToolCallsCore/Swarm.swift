import CoreGraphics
import Foundation

/// One agent in the swarm view, from `collect.py --swarm`. Labels, descriptions
/// and message text come from the agents' logs, so they are bounded and kept
/// to known values here.
public struct SwarmNode: Equatable, Identifiable {
    public let id: String
    public let agent: String        // claude | codex | another agent's catalog id | other
    public let kind: String         // session | subagent | run
    public let label: String
    public let detail: String
    public let model: String
    public let project: String
    public var parent: String       // "" for a session no other agent started
    public let firstTs: Int64
    public let lastTs: Int64
    public let calls: Int
    public let active: Bool
    public let finished: Bool
    /// Messages it sent to or got from another agent (agent lists only).
    public var messages: Int = 0
    /// Its process is alive, or it's a subagent or run still at work (agent lists only).
    public var running: Bool = false

    public init(id: String, agent: String = "claude", kind: String = "session", label: String = "", detail: String = "",
                model: String = "", project: String = "", parent: String = "", firstTs: Int64 = 0, lastTs: Int64 = 0,
                calls: Int = 0, active: Bool = false, finished: Bool = false) {
        self.id = id; self.agent = agent; self.kind = kind; self.label = label; self.detail = detail
        self.model = model; self.project = project; self.parent = parent; self.firstTs = firstTs
        self.lastTs = lastTs; self.calls = calls; self.active = active; self.finished = finished
    }
}

extension SwarmNode {
    static func parse(_ n: [String: Any]) -> SwarmNode? {
        let id = Clean.text(n["id"], max: 120)
        guard !id.isEmpty else { return nil }
        let agent = Clean.agent(n["agent"])
        let kind = Clean.text(n["kind"], max: 10)
        var node = SwarmNode(
            id: id,
            agent: agent,
            kind: ["session", "subagent", "run"].contains(kind) ? kind : "session",
            label: Clean.text(n["label"], max: 80), detail: Clean.text(n["detail"], max: 160),
            model: Clean.text(n["model"], max: 60), project: Clean.text(n["project"], max: 300),
            parent: Clean.text(n["parent"], max: 120),
            firstTs: Clean.ms(n["firstTs"]), lastTs: Clean.ms(n["lastTs"]),
            calls: Clean.count(n["calls"], cap: 10_000_000),
            active: (n["active"] as? Bool) == true, finished: (n["finished"] as? Bool) == true)
        node.messages = Clean.count(n["messages"], cap: 10_000_000)
        node.running = (n["running"] as? Bool) == true
        return node
    }

    /// Nodes from a list, with parents that aren't in it cleared.
    static func parseList(_ value: Any?, max: Int) -> [SwarmNode] {
        var nodes = Clean.list(value, max: max).compactMap(parse)
        let ids = Set(nodes.map(\.id))
        for i in nodes.indices where !ids.contains(nodes[i].parent) { nodes[i].parent = "" }
        return nodes
    }
}

/// One harness's instances added up. An instance is a session or a run;
/// subagents live inside one, so they are counted apart.
public struct Harness: Equatable, Identifiable {
    public let id: String            // claude | codex | another agent's catalog id
    public var running = 0
    public var working = 0
    public var instances = 0
    public var subagents = 0
    public var calls = 0
    public var lastTs: Int64 = 0

    public init(id: String, agents: [SwarmNode]) {
        self.id = id
        for n in agents where n.agent == id {
            calls += n.calls
            lastTs = max(lastTs, n.lastTs)
            if n.kind == "subagent" {
                subagents += 1
                continue
            }
            instances += 1
            if n.running { running += 1 }
            if n.running && n.active { working += 1 }
        }
    }

    /// The harness an agent's id belongs to: "codex:…" is Codex's.
    public static func of(_ agentId: String) -> String {
        let agent = Clean.agent(agentId.components(separatedBy: ":").first)
        return agent == "other" ? "claude" : agent
    }
}

/// Every agent Deckard has seen, from `collect.py --agents`.
public enum AgentList {
    public static func parse(_ object: [String: Any]) -> [SwarmNode] {
        SwarmNode.parseList(object["agents"], max: 300)
    }

    /// Most recently active first; each agent followed by the ones it
    /// started, with how deep each sits (0 for a top-level session).
    public static func grouped(_ agents: [SwarmNode]) -> [(node: SwarmNode, depth: Int)] {
        let sorted = agents.sorted { $0.lastTs > $1.lastTs }
        let ids = Set(sorted.map(\.id))
        var kids: [String: [SwarmNode]] = [:]
        for n in sorted where !n.parent.isEmpty && ids.contains(n.parent) { kids[n.parent, default: []].append(n) }
        var out: [(node: SwarmNode, depth: Int)] = []
        func add(_ n: SwarmNode, _ depth: Int) {
            out.append((node: n, depth: depth))
            for k in kids[n.id] ?? [] { add(k, min(depth + 1, 3)) }
        }
        for n in sorted where n.parent.isEmpty || !ids.contains(n.parent) { add(n, 0) }
        return out
    }
}

/// A message along an edge: "out" from `from` to `to`, "back" the other way.
public struct SwarmEvent: Equatable {
    public let ts: Int64
    public let dir: String
    public let text: String
}

public struct SwarmEdge: Equatable, Identifiable {
    public let from: String
    public let to: String
    public let kind: String          // agent | run
    public let events: [SwarmEvent]
    public var id: String { from + "\n" + to }
}

public struct SwarmGraph: Equatable {
    public let nodes: [SwarmNode]
    public let edges: [SwarmEdge]
    public let minutes: Int

    public static let empty = SwarmGraph(nodes: [], edges: [], minutes: 60)

    public static func parse(_ object: [String: Any]) -> SwarmGraph {
        let nodes = SwarmNode.parseList(object["nodes"], max: 60)
        let ids = Set(nodes.map(\.id))
        let edges: [SwarmEdge] = Clean.list(object["edges"], max: 200).compactMap { e in
            let from = Clean.text(e["from"], max: 120), to = Clean.text(e["to"], max: 120)
            guard ids.contains(from), ids.contains(to) else { return nil }
            let events = Clean.list(e["events"], max: 1000).suffix(30).map { v -> SwarmEvent in
                let dir = Clean.text(v["dir"], max: 5)
                return SwarmEvent(ts: Clean.ms(v["ts"]), dir: dir == "back" ? "back" : "out", text: Clean.text(v["text"], max: 160))
            }
            return SwarmEdge(from: from, to: to, kind: Clean.text(e["kind"], max: 10) == "run" ? "run" : "agent",
                             events: Array(events))
        }
        let minutes = Clean.count(object["minutes"], cap: 10_080)
        return SwarmGraph(nodes: nodes, edges: edges, minutes: minutes == 0 ? 60 : minutes)
    }
}

/// Where each agent goes, as SwarmPage.qml lays it out: agents that talked
/// form trees, each drawn radially in a cell of a grid; sessions that talked
/// to nobody sit in rows along the bottom.
public struct SwarmLayout: Equatable {
    public var positions: [String: CGPoint] = [:]
    /// The top of the solo rows when they sit under trees, else nil.
    public var soloTop: CGFloat?

    public static func compute(_ nodes: [SwarmNode], width w: CGFloat, height h: CGFloat) -> SwarmLayout {
        var layout = SwarmLayout()
        guard w > 0, h > 0, !nodes.isEmpty else { return layout }
        var children: [String: [SwarmNode]] = [:]
        var roots: [SwarmNode] = []
        for n in nodes {
            if n.parent.isEmpty { roots.append(n) } else { children[n.parent, default: []].append(n) }
        }
        for key in children.keys { children[key]?.sort { $0.firstTs < $1.firstTs } }
        let trees = roots.filter { children[$0.id] != nil }.sorted { $0.firstTs < $1.firstTs }
        let solos = roots.filter { children[$0.id] == nil }.sorted { $0.lastTs > $1.lastTs }

        let soloGap: CGFloat = 120, rowH: CGFloat = 86
        let perRow = max(1, Int((w - 40) / soloGap))
        let neededRows = (solos.count + perRow - 1) / perRow
        let soloRows = trees.isEmpty ? neededRows : min(3, neededRows)
        let soloTop = trees.isEmpty ? max(0, (h - CGFloat(soloRows) * rowH) / 2) : h - CGFloat(soloRows) * rowH
        for (i, n) in solos.enumerated() {
            let row = i / perRow, col = i % perRow
            guard row < soloRows else { break }
            let inRow = min(perRow, solos.count - row * perRow)
            let x0 = (w - CGFloat(inRow - 1) * soloGap) / 2
            layout.positions[n.id] = CGPoint(x: x0 + CGFloat(col) * soloGap, y: soloTop + CGFloat(row) * rowH + rowH * 0.4)
        }
        if !trees.isEmpty && !solos.isEmpty { layout.soloTop = soloTop }

        guard !trees.isEmpty else { return layout }
        let top = solos.isEmpty ? h : soloTop - 10
        var cols = max(1, Int((Double(trees.count) * Double(w) / Double(max(1, top))).squareRoot().rounded()))
        cols = min(cols, trees.count)
        let rows = (trees.count + cols - 1) / cols
        let cw = w / CGFloat(cols), ch = top / CGFloat(rows)

        func weight(_ n: SwarmNode) -> CGFloat {
            let kids = children[n.id] ?? []
            return kids.isEmpty ? 1 : kids.reduce(0) { $0 + weight($1) }
        }
        func depth(_ n: SwarmNode) -> Int {
            1 + ((children[n.id] ?? []).map(depth).max() ?? 0)
        }
        for (i, tree) in trees.enumerated() {
            let cx = cw * (CGFloat(i % cols) + 0.5), cy = ch * (CGFloat(i / cols) + 0.5)
            let radius = max(40, min(cw, ch) / 2 - 46)
            let levels = CGFloat(depth(tree) - 1)
            layout.positions[tree.id] = CGPoint(x: cx, y: cy)
            func place(_ n: SwarmNode, _ from: CGFloat, _ to: CGFloat, _ level: CGFloat) {
                let kids = children[n.id] ?? []
                let total = kids.reduce(0) { $0 + weight($1) }
                var a = from
                for k in kids {
                    let span = (to - from) * weight(k) / total
                    let mid = a + span / 2
                    let r = radius * level / levels
                    layout.positions[k.id] = CGPoint(x: cx + cos(mid) * r, y: cy + sin(mid) * r * 0.82)
                    place(k, a, a + span, level + 1)
                    a += span
                }
            }
            // One child hangs below its parent; more fan out all around.
            if children[tree.id]?.count == 1 && levels == 1 {
                place(tree, .pi / 2 - 0.01, .pi / 2 + 0.01, 1)
            } else {
                place(tree, -.pi / 2, .pi * 1.5, 1)
            }
        }
        return layout
    }
}
