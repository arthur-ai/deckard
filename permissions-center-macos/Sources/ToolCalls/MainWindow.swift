import AppKit
import SwiftUI
import ToolCallsCore

/// The detached window: agent-guard, then each agent's hour-by-hour activity,
/// tools, guard activity and permissions. An AppKit window rather than a
/// SwiftUI scene, so it opens only when asked and its timer stops when it closes.
@MainActor
final class MainWindowController: NSObject, NSWindowDelegate {
    static let shared = MainWindowController()

    private var window: NSWindow?
    private var timer: Timer?

    func show() {
        if window == nil {
            let host = NSHostingController(rootView: MainWindowView()
                .environmentObject(StatsModel.shared)
                .environmentObject(GuardModel.shared))
            host.sizingOptions = []
            let window = NSWindow(contentViewController: host)
            window.title = "Agent tool calls"
            window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
            window.setContentSize(NSSize(width: 620, height: 760))
            window.minSize = NSSize(width: 420, height: 360)
            window.isReleasedWhenClosed = false
            window.delegate = self
            window.center()
            window.setFrameAutosaveName("ToolCallsMainWindow")
            self.window = window
        }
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
    }
}

struct MainWindowView: View {
    @EnvironmentObject private var stats: StatsModel
    @EnvironmentObject private var guardModel: GuardModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                header
                Divider()
                GuardPanel()
                ForEach(Array(stats.agents.enumerated()), id: \.offset) { _, agent in
                    AgentSection(agent: agent)
                }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minWidth: 420, minHeight: 360)
        .background(
            // Escape closes the window, as Esc and Q do in the Omarchy plugin.
            Button("") { MainWindowController.shared.close() }
                .keyboardShortcut(.cancelAction)
                .opacity(0)
                .frame(width: 0, height: 0)
        )
    }

    private var header: some View {
        HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: "Agent tool calls · last 24 h").font(.title2.bold())
                Text(verbatim: stats.stats != nil ? stats.updatedText : (stats.failed ? "Couldn't read the agent logs" : ""))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            Text(verbatim: Fmt.number(stats.total))
                .font(.system(size: 34, weight: .bold))
                .foregroundColor(.accentColor)
            Button {
                stats.refresh()
                guardModel.refresh()
            } label: {
                if stats.loading {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "arrow.clockwise")
                }
            }
            .frame(width: 28, height: 28)
            .keyboardShortcut("r", modifiers: .command)
            .help("Refresh (⌘R)")
        }
    }
}
