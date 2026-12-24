import SwiftUI
import ToolCallsCore

/// The window's Activity page: totals, the per-hour chart, each agent's most
/// used tools, the guarded actions and each agent's permission settings.
struct ActivityPage: View {
    @EnvironmentObject private var stats: StatsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            header
            if let current = stats.current {
                ActivitySummaryCards(stats: current)
                ActivityChartCard(stats: current)
                MostUsedPanels(agents: current.agents)
                GuardedActionsTable(stats: current)
                PermissionSettingsTable(agents: current.agents)
            } else {
                Text(verbatim: stats.failed ? "Couldn't read the agent logs" : "Reading the agent logs…")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            TitleBlock(title: "Activity", subtitle: subtitle)
            Spacer()
            Button {
                stats.refresh()
                GuardModel.shared.refresh()
            } label: {
                if stats.loading {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "arrow.clockwise")
                }
            }
            .frame(width: 28, height: 22)
            .help("Refresh (⌘R)")
            Picker("", selection: $stats.hours) {
                Text(verbatim: "24 hours").tag(24)
                Text(verbatim: "7 days").tag(168)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 180)
        }
    }

    private var subtitle: String {
        guard let current = stats.current else { return "" }
        let start = Fmt.windowStart(current.windowStart, now: current.generatedAt, hours: current.hours)
        return "Tool calls from \(start) to now"
    }
}

// ------------------------------------------------------------------ summary cards

struct ActivitySummaryCards: View {
    let stats: Stats

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ForEach(Array(stats.agents.enumerated()), id: \.offset) { _, agent in
                SummaryCard(dot: Theme.agentColor(agent.id), title: agent.name,
                            value: Fmt.number(agent.total), detail: agentDetail(agent), tint: nil)
            }
            SummaryCard(dot: Theme.flagged, title: "Guarded", value: Fmt.number(stats.guarded.count),
                        detail: guardedDetail, tint: stats.guarded.isEmpty ? nil : Theme.flagged)
        }
    }

    private func agentDetail(_ agent: AgentStats) -> String {
        let sessions = Fmt.plural(agent.sessions, "%1 session", "%1 sessions")
        guard let hour = agent.busiestHour else { return sessions }
        return sessions + " · busiest at " + String(format: "%02d", hour) + ":00"
    }

    private var guardedDetail: String {
        let block = stats.guarded.filter { $0.outcome == "block" }.count
        let ask = stats.guarded.filter { $0.outcome == "ask" }.count
        let flag = stats.guarded.filter { $0.outcome == "flag" }.count
        return "\(Fmt.number(block)) blocked · \(Fmt.number(ask)) asked · \(Fmt.number(flag)) flagged"
    }
}

struct SummaryCard: View {
    let dot: Color
    let title: String
    let value: String
    let detail: String
    let tint: Color?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Circle().fill(dot).frame(width: 7, height: 7)
                Text(verbatim: title).font(.callout).lineLimit(1)
            }
            Text(verbatim: value)
                .font(.system(size: 28, weight: .bold))
                .foregroundColor(tint ?? .primary)
            Text(verbatim: detail)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .card(tint: tint)
    }
}

// ------------------------------------------------------------------ chart

struct ActivityChartCard: View {
    let stats: Stats

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(verbatim: stats.bucketHours == 1 ? "Actions per hour" : "Actions per \(stats.bucketHours) hours")
                    .font(.headline)
                Spacer()
                legend
            }
            ActivityChart(stats: stats)
                .frame(height: 170)
        }
        .card()
    }

    private var legend: some View {
        HStack(spacing: 12) {
            ForEach(Array(stats.agents.enumerated()), id: \.offset) { _, agent in
                LegendItem(color: Theme.agentColor(agent.id), text: agent.name)
            }
            LegendItem(color: Theme.flagged, text: "Blocked, asked or flagged")
        }
    }
}

struct LegendItem: View {
    let color: Color
    let text: String

    var body: some View {
        HStack(spacing: 5) {
            RoundedRectangle(cornerRadius: 2).fill(color).frame(width: 8, height: 8)
            Text(verbatim: text).font(.caption).foregroundStyle(.secondary)
        }
    }
}

/// One column per bucket: each agent's calls stacked in its colour, the
/// bucket's guarded calls red at the top. Y ticks at max, half and 0.
struct ActivityChart: View {
    let stats: Stats

    private var totals: [Int] { stats.totalPerBucket }
    private var flagged: [Int] { stats.flaggedPerBucket }
    private var maxValue: Int { max(1, totals.max() ?? 0) }

    var body: some View {
        VStack(spacing: 4) {
            HStack(alignment: .top, spacing: 6) {
                yAxis
                columns
            }
            HStack(spacing: 6) {
                Color.clear.frame(width: 34, height: 1)
                xAxis
            }
        }
    }

    private var yAxis: some View {
        VStack(alignment: .trailing, spacing: 0) {
            Text(verbatim: Fmt.number(maxValue))
            Spacer(minLength: 0)
            Text(verbatim: Fmt.number(maxValue / 2))
            Spacer(minLength: 0)
            Text(verbatim: "0")
        }
        .font(.caption2)
        .foregroundStyle(.secondary)
        .frame(width: 34, alignment: .trailing)
    }

    private var columns: some View {
        GeometryReader { geo in
            HStack(alignment: .bottom, spacing: stats.buckets > 24 ? 2 : 3) {
                ForEach(0..<stats.buckets, id: \.self) { index in
                    BucketColumn(counts: counts(at: index), colors: colors,
                                 flagged: index < flagged.count ? flagged[index] : 0,
                                 maxValue: maxValue, fullHeight: geo.size.height)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height, alignment: .bottom)
            .background(gridLines)
        }
    }

    private var gridLines: some View {
        VStack(spacing: 0) {
            Divider().opacity(0.5)
            Spacer(minLength: 0)
            Divider().opacity(0.5)
            Spacer(minLength: 0)
            Divider()
        }
    }

    private var xAxis: some View {
        let labels = Dictionary(stats.axisLabels().map { ($0.index, $0.text) }, uniquingKeysWith: { first, _ in first })
        return HStack(spacing: stats.buckets > 24 ? 2 : 3) {
            ForEach(0..<stats.buckets, id: \.self) { index in
                Color.clear
                    .frame(maxWidth: .infinity)
                    .frame(height: 14)
                    .overlay(alignment: .leading) {
                        if let text = labels[index] {
                            Text(verbatim: text)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .fixedSize()
                        }
                    }
            }
        }
    }

    private var colors: [Color] { stats.agents.map { Theme.agentColor($0.id) } }

    private func counts(at index: Int) -> [Int] {
        stats.agents.map { index < $0.hourly.count ? $0.hourly[index] : 0 }
    }
}

struct BucketColumn: View {
    let counts: [Int]       // per agent, in agent order (first at the bottom)
    let colors: [Color]
    let flagged: Int
    let maxValue: Int
    let fullHeight: CGFloat

    private var total: Int { counts.reduce(0, +) }

    private func height(_ n: Int) -> CGFloat {
        fullHeight * CGFloat(n) / CGFloat(max(maxValue, 1))
    }

    var body: some View {
        ZStack(alignment: .top) {
            VStack(spacing: 0) {
                ForEach(Array(counts.enumerated().reversed()), id: \.offset) { index, count in
                    Rectangle()
                        .fill(index < colors.count ? colors[index] : Color.accentColor)
                        .frame(height: height(count))
                }
            }
            if flagged > 0 && total > 0 {
                Rectangle()
                    .fill(Theme.flagged)
                    .frame(height: max(2, height(min(flagged, total))))
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: total > 0 ? max(2, height(total)) : 1, alignment: .bottom)
        .background(total > 0 ? Color.clear : Color.primary.opacity(0.12))
        .clipShape(RoundedRectangle(cornerRadius: 2))
        .help("\(Fmt.number(total)) calls" + (flagged > 0 ? ", \(Fmt.number(flagged)) guarded" : ""))
    }
}

// ------------------------------------------------------------------ most used

struct MostUsedPanels: View {
    let agents: [AgentStats]

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ForEach(Array(agents.enumerated()), id: \.offset) { _, agent in
                MostUsedPanel(agent: agent)
            }
        }
    }
}

struct MostUsedPanel: View {
    let agent: AgentStats
    private static let shown = 10

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: "\(agent.name) · most used").font(.headline)
            if agent.total == 0 {
                Text(verbatim: "No tool calls in this time").foregroundStyle(.secondary)
            } else {
                VStack(spacing: 4) {
                    ForEach(Array(agent.tools.prefix(Self.shown).enumerated()), id: \.offset) { _, tool in
                        ToolBarRow(tool: tool, maxTool: max(agent.tools.first?.count ?? 1, 1),
                                   color: Theme.agentColor(agent.id))
                    }
                }
                if otherCalls > 0 {
                    Text(verbatim: Fmt.plural(otherCalls, "+%1 call to other tools", "+%1 calls to other tools"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .card()
    }

    private var otherCalls: Int {
        agent.tools.dropFirst(Self.shown).reduce(agent.otherTools) { $0 + $1.count }
    }
}

// ------------------------------------------------------------------ guarded actions

/// A table's header row of column titles.
struct TableHeader: View {
    let columns: [(String, CGFloat?)]

    var body: some View {
        HStack(spacing: 12) {
            ForEach(Array(columns.enumerated()), id: \.offset) { _, column in
                if let width = column.1 {
                    headerText(column.0).frame(width: width, alignment: .leading)
                } else {
                    headerText(column.0).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func headerText(_ text: String) -> some View {
        Text(verbatim: text.uppercased())
            .font(.caption2.bold())
            .kerning(0.5)
            .foregroundStyle(.secondary)
            .lineLimit(1)
    }
}

struct GuardedActionsTable: View {
    @EnvironmentObject private var window: WindowModel
    let stats: Stats

    private var rows: [GuardedItem] { Array(stats.guarded.prefix(50)) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(verbatim: "Guarded actions").font(.headline)
                Spacer()
                if let newest = stats.guarded.first {
                    Button("See what happened") { window.open(.guarded, event: newest.id) }
                        .buttonStyle(.link)
                }
            }
            if rows.isEmpty {
                Text(verbatim: "Nothing was blocked, asked about or flagged.")
                    .foregroundStyle(.secondary)
                    .card()
            } else {
                VStack(spacing: 0) {
                    TableHeader(columns: [("Time", 90), ("Rule", 60), ("Agent", 110), ("Action", nil), ("Outcome", 130)])
                    ForEach(rows) { item in
                        Divider()
                        GuardedTableRow(item: item, weekView: stats.hours > 24)
                    }
                }
                .card(padding: 0)
            }
        }
    }
}

struct GuardedTableRow: View {
    @EnvironmentObject private var window: WindowModel
    let item: GuardedItem
    let weekView: Bool

    var body: some View {
        HStack(spacing: 12) {
            Text(verbatim: weekView ? Fmt.pattern("EEE HH:mm", ms: item.ts) : Fmt.hm(item.ts))
                .font(.callout)
                .monospacedDigit()
                .frame(width: 90, alignment: .leading)
            OutcomeChip(outcome: item.outcome)
                .frame(width: 60, alignment: .leading)
            Text(verbatim: Words.agentName(item.agent))
                .lineLimit(1)
                .frame(width: 110, alignment: .leading)
            Button {
                window.open(.guarded, event: item.id)
            } label: {
                HStack(spacing: 4) {
                    Text(verbatim: item.tool + " " + item.target)
                        .font(Theme.monoSmall)
                        .underline()
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Image(systemName: "chevron.right").font(.caption2)
                }
                .foregroundColor(.accentColor)
            }
            .buttonStyle(.plain)
            .frame(maxWidth: .infinity, alignment: .leading)
            .help(Words.heading(item))
            Text(verbatim: Words.outcome(item.resolution))
                .font(.callout)
                .lineLimit(1)
                .frame(width: 130, alignment: .leading)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
    }
}

// ------------------------------------------------------------------ permission settings

struct PermissionSettingsTable: View {
    @EnvironmentObject private var window: WindowModel
    let agents: [AgentStats]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            TitleBlock(title: "Permission settings",
                       subtitle: "What each agent may do without asking you, read from its own settings.",
                       font: .headline)
            VStack(spacing: 0) {
                TableHeader(columns: [("Agent", 110), ("Mode", 190), ("Sandbox", 120),
                                      ("Always allowed", nil), ("Settings file", 200)])
                ForEach(Array(agents.enumerated()), id: \.offset) { _, agent in
                    Divider()
                    PermissionSettingsRow(agent: agent)
                }
            }
            .card(padding: 0)

            Button(window.showAllPermissions ? "Hide all rules and projects" : "Show all rules and projects") {
                window.showAllPermissions.toggle()
            }
            .buttonStyle(.link)

            if window.showAllPermissions {
                ForEach(Array(agents.enumerated()), id: \.offset) { _, agent in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(verbatim: agent.name).font(.headline)
                        if let permissions = agent.permissions {
                            PermissionsView(permissions: permissions)
                        } else {
                            Text(verbatim: "Couldn't read this agent's settings").foregroundStyle(.secondary)
                        }
                    }
                    .card()
                }
            }
        }
    }
}

struct PermissionSettingsRow: View {
    let agent: AgentStats
    private static let allowedShown = 5

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Text(verbatim: agent.name)
                .bold()
                .lineLimit(1)
                .frame(width: 110, alignment: .leading)
            if let permissions = agent.permissions {
                modeCell(permissions)
                    .frame(width: 190, alignment: .leading)
                Text(verbatim: permissions.sandboxText(agent: agent.id))
                    .frame(width: 120, alignment: .leading)
                allowedCell(permissions.alwaysAllowed)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text(verbatim: permissions.file)
                    .font(Theme.monoSmall)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .frame(width: 200, alignment: .leading)
            } else {
                Text(verbatim: "Couldn't read this agent's settings")
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
    }

    private func modeCell(_ permissions: Permissions) -> some View {
        let mode = permissions.modeText(agent: agent.id)
        return VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: mode)
                .font(Theme.monoSmall)
                .padding(.horizontal, 5)
                .padding(.vertical, 1)
                .background(RoundedRectangle(cornerRadius: 3).fill(Color.primary.opacity(0.08)))
            Text(verbatim: Words.modeDescription(mode))
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func allowedCell(_ allowed: [String]) -> some View {
        if allowed.isEmpty {
            Text(verbatim: "None").foregroundStyle(.secondary)
        } else {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Array(allowed.prefix(Self.allowedShown).enumerated()), id: \.offset) { _, rule in
                    Text(verbatim: rule)
                        .font(Theme.monoSmall)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                if allowed.count > Self.allowedShown {
                    Text(verbatim: "+\(Fmt.number(allowed.count - Self.allowedShown)) more")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }
}
