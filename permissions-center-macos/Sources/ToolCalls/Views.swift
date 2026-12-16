import AppKit
import SwiftUI
import ToolCallsCore

// Text from agent logs and config files is always shown with
// Text(verbatim:), so nothing in it is read as Markdown.

enum Theme {
    /// Calls agent-guard blocked, asked about or flagged.
    static let flagged = Color.red

    /// block red, ask plain, flag accent: GuardActivity.qml's colors.
    static func outcomeColor(_ outcome: String) -> Color {
        switch outcome {
        case "block": return .red
        case "ask": return .primary
        default: return .accentColor
        }
    }
}

struct SectionHeading: View {
    let title: String
    init(_ title: String) { self.title = title }

    var body: some View {
        Text(verbatim: title.uppercased())
            .font(.caption.bold())
            .kerning(0.6)
            .foregroundStyle(.secondary)
            .padding(.top, 8)
    }
}

struct Chip: View {
    let text: String
    let color: Color

    var body: some View {
        Text(verbatim: text)
            .font(.caption.bold())
            .foregroundColor(color)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .frame(minWidth: 52)
            .background(color.opacity(0.16))
            .clipShape(RoundedRectangle(cornerRadius: 3))
    }
}

// ------------------------------------------------------------------ popup

/// The card the menu-bar item opens: each agent's total as a bar whose red
/// end is the flagged share, when it was read, and the window button.
struct PopupView: View {
    @EnvironmentObject private var stats: StatsModel

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: "Agent tool calls · last 24 h").font(.headline)

            if stats.failed && stats.stats == nil {
                Text(verbatim: "Couldn't read the agent logs")
                    .fixedSize(horizontal: false, vertical: true)
            }

            ForEach(Array(stats.agents.enumerated()), id: \.offset) { _, agent in
                VStack(alignment: .leading, spacing: 3) {
                    HStack {
                        Text(verbatim: agent.name).lineLimit(1)
                        Spacer()
                        Text(verbatim: Fmt.number(agent.total)).bold()
                    }
                    AgentTotalBar(total: agent.total, flagged: agent.flagged, maxTotal: stats.maxAgentTotal)
                }
            }

            HStack {
                Text(verbatim: stats.updatedText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer()
                Button {
                    MainWindowController.shared.show()
                } label: {
                    Label("Open window", systemImage: "macwindow")
                }
            }
            .padding(.top, 2)

            Divider()
            HStack {
                Spacer()
                Button("Quit Tool Calls") { NSApp.terminate(nil) }
                    .buttonStyle(.borderless)
                    .font(.caption)
            }
        }
        .padding(14)
        .frame(width: 280)
        .help(Fmt.plural(stats.total, "%1 tool call in the last 24 hours", "%1 tool calls in the last 24 hours"))
        .onAppear { stats.refresh() }
        // onAppear may fire only the first time the popup opens; the popup's
        // panel becomes key each time it opens. (The window becoming key
        // refreshes too, which it does anyway.)
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            stats.refresh()
        }
    }
}

/// One agent's total against the busiest agent's, red at its end for the
/// calls agent-guard caught.
struct AgentTotalBar: View {
    let total: Int
    let flagged: Int
    let maxTotal: Int

    var body: some View {
        GeometryReader { geo in
            let height = geo.size.height
            let fill = maxTotal > 0 ? max(total > 0 ? height : 0, geo.size.width * CGFloat(total) / CGFloat(maxTotal)) : 0
            let red = flagged > 0 && total > 0 ? max(height, fill * CGFloat(flagged) / CGFloat(total)) : 0
            ZStack(alignment: .leading) {
                Capsule().fill(Color.primary.opacity(0.12))
                Capsule().fill(Color.accentColor).frame(width: fill)
                if red > 0 {
                    Capsule().fill(Theme.flagged).frame(width: red).offset(x: fill - red)
                }
            }
            .animation(.easeOut(duration: 0.18), value: fill)
        }
        .frame(height: 4)
    }
}

// ------------------------------------------------------------------ window sections

struct AgentSection: View {
    let agent: AgentStats

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Divider()
            HStack {
                Text(verbatim: agent.name).font(.title3.bold()).lineLimit(1)
                Spacer()
                if agent.sessions > 0 {
                    Text(verbatim: Fmt.plural(agent.sessions, "%1 session", "%1 sessions"))
                        .foregroundStyle(.secondary)
                }
                Text(verbatim: Fmt.number(agent.total)).font(.title3.bold())
            }

            if agent.total > 0 {
                HourlyChart(hourly: agent.hourly, flagged: agent.flaggedHourly)
                    .frame(height: 44)
                HStack {
                    Text(verbatim: "24 h ago")
                    Spacer()
                    Text(verbatim: "now")
                }
                .font(.caption)
                .foregroundStyle(.secondary)

                let maxTool = max(agent.tools.first?.count ?? 1, 1)
                VStack(spacing: 2) {
                    ForEach(Array(agent.tools.enumerated()), id: \.offset) { _, tool in
                        ToolRow(tool: tool, maxTool: maxTool)
                    }
                }
            } else {
                Text(verbatim: "No tool calls in the last 24 hours").foregroundStyle(.secondary)
            }

            if agent.otherTools > 0 {
                Text(verbatim: Fmt.plural(agent.otherTools, "and %1 call to other tools", "and %1 calls to other tools"))
                    .foregroundStyle(.secondary)
            }

            if agent.guardActivity.total > 0 {
                GuardActivityView(activity: agent.guardActivity)
            }

            if let permissions = agent.permissions {
                PermissionsView(permissions: permissions)
            }
        }
    }
}

/// 24 hourly columns, oldest first; each column's flagged share is red at its top.
struct HourlyChart: View {
    let hourly: [Int]
    let flagged: [Int]

    var body: some View {
        GeometryReader { geo in
            let maxHour = CGFloat(max(hourly.max() ?? 0, 1))
            HStack(alignment: .bottom, spacing: 2) {
                ForEach(0..<24, id: \.self) { hour in
                    let count = hour < hourly.count ? hourly[hour] : 0
                    let caught = hour < flagged.count ? flagged[hour] : 0
                    let height = count > 0 ? max(2, geo.size.height * CGFloat(count) / maxHour) : 1
                    ZStack(alignment: .top) {
                        RoundedRectangle(cornerRadius: 2)
                            .fill(count > 0 ? Color.accentColor : Color.primary.opacity(0.15))
                        if caught > 0 && count > 0 {
                            RoundedRectangle(cornerRadius: 2)
                                .fill(Theme.flagged)
                                .frame(height: max(2, height * CGFloat(caught) / CGFloat(count)))
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .frame(height: height)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height, alignment: .bottom)
            .animation(.easeOut(duration: 0.18), value: hourly)
        }
    }
}

/// A tool's calls against the busiest tool's, red at the bar's end for the
/// calls agent-guard caught.
struct ToolRow: View {
    let tool: ToolCount
    let maxTool: Int

    var body: some View {
        ZStack {
            GeometryReader { geo in
                let width = geo.size.width * CGFloat(tool.count) / CGFloat(maxTool)
                let red = tool.flagged > 0 && tool.count > 0 ? max(4, width * CGFloat(tool.flagged) / CGFloat(tool.count)) : 0
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 3)
                        .fill(Color.accentColor.opacity(0.18))
                        .frame(width: width)
                    if red > 0 {
                        RoundedRectangle(cornerRadius: 3)
                            .fill(Theme.flagged.opacity(0.55))
                            .frame(width: red)
                            .offset(x: width - red)
                    }
                }
                .frame(height: max(0, geo.size.height - 4))
                .frame(maxHeight: .infinity)
            }
            HStack(spacing: 8) {
                Text(verbatim: tool.name).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 8)
                Text(verbatim: Fmt.number(tool.count))
            }
            .padding(.horizontal, 8)
        }
        .frame(height: 22)
    }
}

/// What agent-guard stopped, asked about or flagged for one agent in the
/// last 24 hours, newest first.
struct GuardActivityView: View {
    let activity: GuardActivity

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            SectionHeading("Protected-file attempts · last 24 h")
            Text(verbatim: summary).fixedSize(horizontal: false, vertical: true)
            ForEach(Array(activity.recent.enumerated()), id: \.offset) { _, event in
                HStack(spacing: 8) {
                    Text(verbatim: Fmt.time(ms: event.ts))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Circle()
                        .fill(Theme.outcomeColor(event.outcome))
                        .frame(width: 6, height: 6)
                    Text(verbatim: event.tool).bold()
                    Text(verbatim: event.target)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private var summary: String {
        [
            activity.block > 0 ? Fmt.plural(activity.block, "%1 blocked", "%1 blocked") : nil,
            activity.ask > 0 ? Fmt.plural(activity.ask, "%1 asked", "%1 asked") : nil,
            activity.flag > 0 ? Fmt.plural(activity.flag, "%1 flagged", "%1 flagged") : nil,
        ].compactMap { $0 }.joined(separator: " · ")
    }
}

/// One agent's permission setup as collect.py read it from the agent's own
/// config. Config values are shown as written, since they're what you'd type
/// to change them.
struct PermissionsView: View {
    let permissions: Permissions

    private static let settingNames = [
        "mode": "Mode", "sandbox": "Sandbox", "approval": "Approval",
        "network": "Network", "profile": "Profile", "bypassDisabled": "Bypass mode off",
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            SectionHeading("Permissions").padding(.top, 2)

            ForEach(Array(permissions.settings.enumerated()), id: \.offset) { _, setting in
                HStack(spacing: 12) {
                    Text(verbatim: Self.settingNames[setting.key] ?? setting.key)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .frame(width: 120, alignment: .leading)
                    Text(verbatim: valueText(setting.value))
                        .opacity(setting.value.isEmpty ? 0.5 : 1)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                }
            }

            if permissions.rules.isEmpty {
                Text(verbatim: "No allow, ask or deny rules")
                    .foregroundStyle(.secondary)
                    .padding(.top, 6)
            } else {
                SectionHeading(Fmt.plural(permissions.rules.count, "%1 rule", "%1 rules"))
                ForEach(Array(permissions.rules.enumerated()), id: \.offset) { _, rule in
                    HStack(spacing: 8) {
                        Chip(text: decisionName(rule.decision), color: decisionColor(rule.decision))
                        Text(verbatim: rule.rule).lineLimit(1).truncationMode(.middle)
                        Spacer(minLength: 8)
                        Text(verbatim: scopeText(rule.scope))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.head)
                            .frame(maxWidth: 180, alignment: .trailing)
                    }
                }
            }

            if !permissions.projects.isEmpty {
                SectionHeading(permissions.projectKey == "trust"
                    ? Fmt.plural(permissions.projects.count, "%1 trusted project", "%1 trusted projects")
                    : Fmt.plural(permissions.projects.count, "%1 project with its own mode", "%1 projects with their own mode"))
                ForEach(Array(permissions.projects.enumerated()), id: \.offset) { _, project in
                    HStack(spacing: 12) {
                        Text(verbatim: project.path).lineLimit(1).truncationMode(.middle)
                        Spacer(minLength: 8)
                        Text(verbatim: project.value).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }

            if permissions.hooks > 0 {
                Text(verbatim: Fmt.plural(permissions.hooks,
                                          "%1 hook runs before tool calls and can approve or block them",
                                          "%1 hooks run before tool calls and can approve or block them"))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 4)
            }
        }
    }

    private func valueText(_ value: String) -> String {
        if value.isEmpty { return "not set (agent default)" }
        return value
    }

    private func scopeText(_ scope: String) -> String {
        switch scope {
        case "user": return "user settings"
        case "managed": return "managed policy"
        default: return scope
        }
    }

    private func decisionName(_ decision: String) -> String {
        switch decision {
        case "allow": return "Allow"
        case "deny": return "Deny"
        default: return "Ask"
        }
    }

    private func decisionColor(_ decision: String) -> Color {
        switch decision {
        case "deny": return .red
        case "allow": return .accentColor
        default: return .primary
        }
    }
}
