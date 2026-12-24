import AppKit
import SwiftUI
import ToolCallsCore

/// The detached window: a sidebar with the Govern and Activity
/// pages, and the guarded-action detail page. An AppKit window rather than a
/// SwiftUI scene, so it opens only when asked and its timer stops when it closes.
@MainActor
final class MainWindowController: NSObject, NSWindowDelegate {
    static let shared = MainWindowController()

    private var window: NSWindow?
    private var timer: Timer?

    /// Open the window in front, on `page`; for .guarded, on `event` (else
    /// the newest guarded action).
    func show(page: Page = .live, event: String? = nil) {
        if window == nil {
            let host = NSHostingController(rootView: MainWindowView()
                .environmentObject(StatsModel.shared)
                .environmentObject(GuardModel.shared)
                .environmentObject(WindowModel.shared)
                .environmentObject(LiveModel.shared)
                .environmentObject(SwarmModel.shared)
                .environmentObject(AgentsModel.shared))
            host.sizingOptions = []
            let window = NSWindow(contentViewController: host)
            window.title = "Deckard"
            window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
            window.setContentSize(NSSize(width: 1100, height: 800))
            window.minSize = NSSize(width: 900, height: 520)
            window.isReleasedWhenClosed = false
            window.delegate = self
            window.center()
            window.setFrameAutosaveName("DeckardMainWindow")
            self.window = window
        }
        WindowModel.shared.open(page, event: event)
        if #available(macOS 14, *) {
            NSApp.activate()
        } else {
            NSApp.activate(ignoringOtherApps: true)
        }
        window?.makeKeyAndOrderFront(nil)

        StatsModel.shared.refresh()
        GuardModel.shared.refresh()
        // Live while the window is up, idle while it's closed.
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { _ in
            Task { @MainActor in StatsModel.shared.refresh() }
        }
    }

    func close() {
        window?.performClose(nil)
    }

    func windowWillClose(_ notification: Notification) {
        timer?.invalidate()
        timer = nil
        LiveModel.shared.setActive(false)
        SwarmModel.shared.setActive(false)
        LiveModel.agentCalls.setActive(false)
        AgentsModel.shared.setActive(false)
    }
}

struct MainWindowView: View {
    @EnvironmentObject private var stats: StatsModel
    @EnvironmentObject private var guardModel: GuardModel
    @EnvironmentObject private var window: WindowModel

    var body: some View {
        HStack(spacing: 0) {
            Sidebar()
                .frame(width: 210)
            Divider()
            ScrollView {
                page
                    .padding(24)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .frame(minWidth: 900, minHeight: 520)
        .background(shortcuts)
    }

    @ViewBuilder
    private var page: some View {
        switch window.page {
        case .live: LivePage()
        case .activity: ActivityPage()
        case .swarm: SwarmPage()
        case .agents: AgentsPage()
        case .harness: HarnessPage()
        case .protected: ProtectedPage()
        case .guarded: GuardedPage()
        }
    }

    /// Escape closes the window, as Esc and Q do in the Omarchy plugin; ⌘R
    /// refreshes on every page.
    private var shortcuts: some View {
        ZStack {
            Button("") { MainWindowController.shared.close() }
                .keyboardShortcut(.cancelAction)
            Button("") {
                stats.refresh()
                guardModel.refresh()
            }
            .keyboardShortcut("r", modifiers: .command)
        }
        .opacity(0)
        .frame(width: 0, height: 0)
    }
}

struct Sidebar: View {
    @EnvironmentObject private var guardModel: GuardModel
    @EnvironmentObject private var window: WindowModel

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Image(nsImage: Owl.image(height: 18))
                    .renderingMode(.template)
                    .foregroundColor(.accentColor)
                    .frame(width: 28, height: 28)
                    .background(RoundedRectangle(cornerRadius: 6).fill(Color.accentColor.opacity(0.15)))
                Text(verbatim: "Deckard").font(.headline)
            }
            .padding(.bottom, 14)

            SidebarItem(title: "Tool calls", icon: "list.bullet.rectangle",
                        selected: window.page == .live || (window.page == .guarded && window.returnPage == .live)) {
                window.open(.live)
            }
            SidebarItem(title: "Activity", icon: "chart.bar",
                        selected: window.page == .activity || (window.page == .guarded && window.returnPage == .activity)) {
                window.open(.activity)
            }
            SidebarItem(title: "Swarm", icon: "point.3.connected.trianglepath.dotted", selected: window.page == .swarm) {
                window.open(.swarm)
            }
            SidebarItem(title: "Agents", icon: "cpu",
                        selected: [.agents, .harness].contains(window.page) || (window.page == .guarded && window.returnPage == .harness)) {
                window.open(.agents)
            }
            SidebarItem(title: "Govern", icon: "lock", selected: window.page == .protected) {
                window.open(.protected)
            }

            Spacer()
            statusCard
            Text(verbatim: "Reads the logs in ~/.claude and ~/.codex. Other agents you govern are listed from Deckard's own hook.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 6)
        }
        .padding(14)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Color.primary.opacity(0.03))
    }

    private var statusCard: some View {
        let enabled = guardModel.enabled
        let rules = guardModel.liveRules.count
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 5) {
                Circle().fill(enabled ? Color.green : Color.secondary).frame(width: 7, height: 7)
                Text(verbatim: enabled ? "Guard on" : "Guard off").font(.callout.weight(.semibold))
            }
            Text(verbatim: Fmt.plural(rules, "%1 rule", "%1 rules") + " · checked before every action")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .card(tint: enabled ? Color.green : nil, padding: 10)
    }
}

struct SidebarItem: View {
    let title: String
    let icon: String
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon).frame(width: 16)
                Text(verbatim: title)
                Spacer()
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .contentShape(Rectangle())
            .background(RoundedRectangle(cornerRadius: 6).fill(selected ? Color.primary.opacity(0.10) : Color.clear))
        }
        .buttonStyle(.plain)
    }
}
