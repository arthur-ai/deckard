import AppKit
import SwiftUI
import ToolCallsCore

// Text from agent logs and config files is always shown with
// Text(verbatim:), so nothing in it is read as Markdown.

enum Theme {
    /// Calls agent-guard blocked, asked about or flagged.
    static let flagged = Color.red

    /// Each agent's colour in bars and the activity chart.
    static func agentColor(_ id: String) -> Color {
        switch id {
        case "claude": return Color(red: 0.42, green: 0.80, blue: 0.68)
        case "codex": return Color(red: 0.42, green: 0.52, blue: 0.98)
        default: return .orange
        }
    }

    static let mono = Font.system(.callout, design: .monospaced)
    static let monoSmall = Font.system(.caption, design: .monospaced)
}

struct SectionHeading: View {
    let title: String
    init(_ title: String) { self.title = title }

    var body: some View {
        Text(verbatim: title.uppercased())
            .font(.caption.bold())
            .kerning(0.6)
            .foregroundStyle(.secondary)
            .padding(.top, 4)
    }
}

/// A page or card title with an optional subtitle.
struct TitleBlock: View {
    let title: String
    var subtitle: String = ""
    var font: Font = .title2.bold()

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: title).font(font)
            if !subtitle.isEmpty {
                Text(verbatim: subtitle)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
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

/// BLOCK filled, ASK outlined, FLAG dashed: the design's outcome chips.
struct OutcomeChip: View {
    let outcome: String

    var body: some View {
        switch outcome {
        case "block":
            label
                .foregroundColor(.white)
                .background(RoundedRectangle(cornerRadius: 3).fill(Theme.flagged))
        case "ask":
            label
                .foregroundColor(Theme.flagged)
                .overlay(RoundedRectangle(cornerRadius: 3).stroke(Theme.flagged, lineWidth: 1))
        default:
            label
                .foregroundColor(Theme.flagged)
                .overlay(RoundedRectangle(cornerRadius: 3)
                    .stroke(Theme.flagged, style: StrokeStyle(lineWidth: 1, dash: [3, 2])))
        }
    }

    private var label: some View {
        Text(verbatim: Words.actionName(outcome).uppercased())
            .font(.system(size: 10, weight: .bold))
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
    }
}

/// A rounded panel; a tint colours its background and border.
struct CardBackground: ViewModifier {
    var tint: Color?
    var padding: CGFloat = 14

    func body(content: Content) -> some View {
        let color = tint ?? Color.primary
        return content
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 8).fill(color.opacity(tint == nil ? 0.04 : 0.10)))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(color.opacity(tint == nil ? 0.12 : 0.40), lineWidth: 1))
    }
}

extension View {
    func card(tint: Color? = nil, padding: CGFloat = 14) -> some View {
        modifier(CardBackground(tint: tint, padding: padding))
    }
}

/// "Guard on" / "Guard off" with a dot.
struct GuardPill: View {
    let enabled: Bool

    var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(enabled ? Color.green : Color.secondary)
                .frame(width: 6, height: 6)
            Text(verbatim: enabled ? "Guard on" : "Guard off")
                .font(.caption.weight(.medium))
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Capsule().fill((enabled ? Color.green : Color.secondary).opacity(0.15)))
    }
}

// ------------------------------------------------------------------ popup

/// The menu-bar item's popup. SwiftUI has no way to close a MenuBarExtra
/// window, and showing another window doesn't close it.
@MainActor
enum MenuPopup {
    fileprivate static weak var window: NSWindow?

    /// Close the popup and open the main window on `page`.
    static func leave(for page: Page, event: String? = nil) {
        close()
        MainWindowController.shared.show(page: page, event: event)
    }

    private static func close() {
        let popup = window
        // As a second click on the owl would, so the next click opens the
        // popup again. The item is found by name: SwiftUI doesn't hand it out.
        let key = "statusItem"
        for bar in NSApp.windows where bar.responds(to: Selector((key))) {
            if let button = (bar.value(forKey: key) as? NSStatusItem)?.button, button.state == .on {
                button.performClick(nil)
                break
            }
        }
        // In case that only switched the owl off.
        DispatchQueue.main.async {
            if let popup = popup, popup.isVisible { popup.orderOut(nil) }
        }
    }

    /// Notes which window the popup is in.
    struct WindowReader: NSViewRepresentable {
        final class Reader: NSView {
            override func viewDidMoveToWindow() {
                super.viewDidMoveToWindow()
                if let window = window { MenuPopup.window = window }
            }
        }
        func makeNSView(context: Context) -> Reader { Reader() }
        func updateNSView(_ view: Reader, context: Context) {}
    }
}

/// The card the menu-bar item opens: the day's totals per agent by kind of
/// action, the newest guarded actions, and the ways into the window.
struct PopupView: View {
    @EnvironmentObject private var stats: StatsModel
    @EnvironmentObject private var guardModel: GuardModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header

            if stats.failed && stats.stats == nil {
                Text(verbatim: "Couldn't read the agent logs")
                    .fixedSize(horizontal: false, vertical: true)
            }

            ForEach(Array(stats.agents.enumerated()), id: \.offset) { _, agent in
                AgentPopupCard(agent: agent)
            }

            SectionHeading("Guarded today")
            guardedList

            Divider()
            buttons
            footer
        }
        .background(MenuPopup.WindowReader())
        .padding(14)
        .frame(width: 360)
        .help(Fmt.plural(stats.total, "%1 tool call in the last 24 hours", "%1 tool calls in the last 24 hours"))
        .onAppear {
            stats.refresh()
            guardModel.refresh()
        }
        // onAppear may fire only the first time the popup opens; the popup's
        // panel becomes key each time it opens. (The window becoming key
        // refreshes too, which it does anyway.)
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { _ in
            stats.refresh()
            guardModel.refresh()
        }
    }

    private var header: some View {
        HStack(alignment: .center, spacing: 10) {
            Image(nsImage: Owl.image(height: 22))
                .renderingMode(.template)
                .foregroundColor(.accentColor)
                .frame(width: 32, height: 32)
                .background(RoundedRectangle(cornerRadius: 7).fill(Color.accentColor.opacity(0.15)))
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: "Last 24 hours").font(.headline)
                Text(verbatim: actionsText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            if let status = guardModel.status {
                GuardPill(enabled: status.enabled)
            }
        }
    }

    private var actionsText: String {
        guard stats.stats != nil else { return "" }
        let active = stats.agents.filter { $0.total > 0 }.count
        return Fmt.plural(stats.total, "%1 action", "%1 actions") + " by " + Fmt.plural(active, "%1 agent", "%1 agents")
    }

    private var todayItems: [GuardedItem] {
        Array((stats.stats?.recentGuarded(hours: 24) ?? []).prefix(3))
    }

    @ViewBuilder
    private var guardedList: some View {
        if todayItems.isEmpty {
            Text(verbatim: "Nothing guarded today")
                .font(.callout)
                .foregroundStyle(.secondary)
        } else {
            VStack(spacing: 6) {
                ForEach(todayItems) { item in
                    GuardedPopupRow(item: item)
                }
            }
        }
    }

    private var buttons: some View {
        HStack(spacing: 8) {
            Button {
                MenuPopup.leave(for: .live)
            } label: {
                Text(verbatim: "Open tool calls").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            Button {
                MenuPopup.leave(for: .protected)
            } label: {
                Text(verbatim: "Govern").frame(maxWidth: .infinity)
            }
            .controlSize(.large)
        }
    }

    private var footer: some View {
        HStack {
            Text(verbatim: stats.updatedText)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            Spacer()
            Button("Quit Tool Calls") { NSApp.terminate(nil) }
                .buttonStyle(.borderless)
                .font(.caption)
        }
    }
}

/// One agent in the popup: total, guarded count, and a bar of its calls by
/// kind with the counts under it, largest first.
struct AgentPopupCard: View {
    let agent: AgentStats

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Circle().fill(Theme.agentColor(agent.id)).frame(width: 8, height: 8)
                Text(verbatim: agent.name).font(.headline).lineLimit(1)
                Spacer()
                if agent.flagged > 0 {
                    Text(verbatim: Fmt.number(agent.flagged) + " guarded")
                        .font(.caption.weight(.semibold))
                        .foregroundColor(Theme.flagged)
                }
                Text(verbatim: Fmt.number(agent.total)).font(.title3.bold())
            }
            CategoryBar(categories: agent.categories.ordered, color: Theme.agentColor(agent.id))
            HStack(spacing: 0) {
                ForEach(Array(agent.categories.ordered.enumerated()), id: \.offset) { _, category in
                    HStack(spacing: 4) {
                        Text(verbatim: category.label).foregroundStyle(.secondary)
                        Text(verbatim: Fmt.number(category.count)).bold()
                    }
                    .font(.caption)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .card(padding: 12)
    }
}

/// A thin bar split by kind of action, in the order given.
struct CategoryBar: View {
    let categories: [CategoryCount]
    let color: Color

    var body: some View {
        GeometryReader { geo in
            HStack(spacing: 2) {
                ForEach(Array(categories.enumerated()), id: \.offset) { index, category in
                    if category.count > 0 {
                        Capsule()
                            .fill(segmentColor(index: index, key: category.key))
                            .frame(width: width(of: category, in: geo.size.width))
                    }
                }
                Spacer(minLength: 0)
            }
            .background(Capsule().fill(Color.primary.opacity(0.10)))
        }
        .frame(height: 5)
    }

    private var total: Int { categories.reduce(0) { $0 + $1.count } }

    private func width(of category: CategoryCount, in full: CGFloat) -> CGFloat {
        let parts = categories.filter { $0.count > 0 }.count
        guard total > 0, parts > 0 else { return 0 }
        let usable = max(0, full - CGFloat(parts - 1) * 2)
        return max(2, usable * CGFloat(category.count) / CGFloat(total))
    }

    private func segmentColor(index: Int, key: String) -> Color {
        if key == "other" { return Color.secondary.opacity(0.6) }
        let opacities: [Double] = [1.0, 0.75, 0.55, 0.4]
        return color.opacity(opacities[min(index, opacities.count - 1)])
    }
}

/// A guarded action in the popup; clicking it opens its detail in the window.
struct GuardedPopupRow: View {
    let item: GuardedItem

    var body: some View {
        Button {
            MenuPopup.leave(for: .guarded, event: item.id)
        } label: {
            HStack(alignment: .top, spacing: 8) {
                OutcomeChip(outcome: item.outcome)
                    .padding(.top, 1)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: Words.sentence(item))
                        .font(.callout)
                        .lineLimit(1)
                    Text(verbatim: item.target)
                        .font(Theme.monoSmall)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer(minLength: 4)
                Text(verbatim: Fmt.hm(item.ts))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
            .card(tint: item.outcome == "block" ? Theme.flagged : nil, padding: 9)
        }
        .buttonStyle(.plain)
        .help("See what happened")
    }
}

// ------------------------------------------------------------------ shared window parts

/// A tool's calls against the busiest tool's, red at the bar's end for the
/// calls agent-guard caught.
struct ToolBarRow: View {
    let tool: ToolCount
    let maxTool: Int
    let color: Color

    var body: some View {
        HStack(spacing: 10) {
            Text(verbatim: tool.name)
                .font(Theme.monoSmall)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(width: 140, alignment: .leading)
            GeometryReader { geo in
                bar(width: geo.size.width)
            }
            Text(verbatim: Fmt.number(tool.count))
                .font(.caption)
                .monospacedDigit()
                .frame(width: 48, alignment: .trailing)
        }
        .frame(height: 20)
        .help(tool.flagged > 0 ? Fmt.plural(tool.flagged, "%1 call guarded", "%1 calls guarded") : "")
    }

    private func bar(width full: CGFloat) -> some View {
        let width = max(3, full * CGFloat(tool.count) / CGFloat(max(maxTool, 1)))
        let red = tool.flagged > 0 && tool.count > 0 ? min(width, max(4, width * CGFloat(tool.flagged) / CGFloat(tool.count))) : 0
        return ZStack(alignment: .leading) {
            Capsule().fill(Color.primary.opacity(0.08))
            Capsule().fill(color).frame(width: width)
            if red > 0 {
                Capsule().fill(Theme.flagged).frame(width: red).offset(x: width - red)
            }
        }
        .frame(height: 5)
        .frame(maxHeight: .infinity)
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
