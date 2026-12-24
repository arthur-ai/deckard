import SwiftUI
import ToolCallsCore

/// The window's first page: every tool call as it happens, newest first,
/// from `collect.py --live` every two seconds. A guarded row opens its detail;
/// any other row expands to show its whole command or path.
struct LivePage: View {
    @EnvironmentObject private var live: LiveModel

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(verbatim: "Tool calls").font(.title2.bold())
                LiveIndicator(paused: live.paused)
            }
            Text(verbatim: live.failed && live.calls.isEmpty
                 ? "Couldn't read the agents' logs."
                 : "Every tool call Claude Code, Codex and the agents you govern make, newest first. Click a row to see all of it.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 12) {
                Picker("", selection: $live.agentFilter) {
                    Text(verbatim: "All agents").tag("all")
                    Text(verbatim: "Claude Code").tag("claude")
                    Text(verbatim: "Codex").tag("codex")
                    ForEach(live.otherAgents, id: \.self) { id in Text(verbatim: harnessName(id)).tag(id) }
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .frame(width: 150)
                Picker("", selection: $live.guardedOnly) {
                    Text(verbatim: "All").tag(false)
                    Text(verbatim: "Guarded").tag(true)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .frame(width: 160)
                Button {
                    live.paused.toggle()
                } label: {
                    Label(live.paused ? "Resume" : "Pause", systemImage: live.paused ? "play.fill" : "pause.fill")
                }
                Spacer()
            }

            CallTable(rows: live.rows, fresh: live.fresh,
                      emptyText: live.calls.isEmpty ? "No tool calls in the last 24 hours." : "No tool calls match these filters.")
        }
    }
}

/// The table of tool calls on the Tool calls page and on a harness's page.
struct CallTable: View {
    let rows: [LiveCall]
    let fresh: Set<String>
    let emptyText: String
    var showAgent = true
    /// Name each call's instance (by agent id) rather than its harness. They're
    /// named after their project, so this drops the Project column.
    var names: [String: String]?
    @State private var expanded: Set<String> = []

    private var columns: [(String, CGFloat?)] {
        var columns: [(String, CGFloat?)] = [("Time", 70), ("Agent", 90), ("Tool", 110), ("What", nil), ("Project", 120), ("Outcome", 80)]
        if !showAgent {
            columns.remove(at: 1)
        } else if names != nil {
            columns[1] = ("Instance", 150)
            columns.remove(at: 4)
        }
        return columns
    }

    var body: some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns)
            if rows.isEmpty {
                Divider()
                Text(verbatim: emptyText)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
            ForEach(rows) { call in
                Divider()
                LiveRow(call: call, open: expanded.contains(call.id), fresh: fresh.contains(call.id), showAgent: showAgent,
                        instance: names.map { $0[call.agentId] ?? call.projectName }) {
                    if expanded.contains(call.id) { expanded.remove(call.id) } else { expanded.insert(call.id) }
                }
            }
        }
        .card(padding: 0)
    }
}

struct LiveIndicator: View {
    let paused: Bool
    @State private var dim = false

    var body: some View {
        HStack(spacing: 5) {
            Circle()
                .fill(paused ? Color.secondary : Color.accentColor)
                .frame(width: 7, height: 7)
                .opacity(paused ? 1 : (dim ? 0.35 : 1))
                .animation(paused ? nil : .easeInOut(duration: 0.9).repeatForever(autoreverses: true), value: dim)
                .onAppear { dim = true }
            Text(verbatim: paused ? "Paused" : "Live")
                .font(.callout.weight(.semibold))
                .foregroundColor(paused ? .secondary : .accentColor)
        }
    }
}

struct LiveRow: View {
    @EnvironmentObject private var window: WindowModel
    let call: LiveCall
    let open: Bool
    let fresh: Bool
    var showAgent = true
    /// The instance's name, shown instead of the harness and the project.
    var instance: String?
    let toggle: () -> Void
    @State private var flash = 0.0
    @State private var hovering = false

    private var timeText: String {
        Calendar.current.isDateInToday(Fmt.date(call.ts)) ? Fmt.hms(call.ts) : Fmt.pattern("EEE HH:mm", ms: call.ts)
    }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Text(verbatim: timeText)
                .font(.callout)
                .monospacedDigit()
                .foregroundStyle(.secondary)
                .frame(width: 70, alignment: .leading)
            if showAgent {
                HStack(spacing: 5) {
                    RoundedRectangle(cornerRadius: 2).fill(Theme.agentColor(call.agent)).frame(width: 7, height: 7)
                    Text(verbatim: instance ?? (call.agent == "claude" ? "Claude" : call.agentName.isEmpty ? Words.agentName(call.agent) : call.agentName)).lineLimit(1)
                }
                .frame(width: instance == nil ? 90 : 150, alignment: .leading)
            }
            Text(verbatim: call.shortTool)
                .font(.callout.bold())
                .lineLimit(1)
                .frame(width: 110, alignment: .leading)
                .help(call.tool)
            Text(verbatim: call.text)
                .font(Theme.monoSmall)
                .lineLimit(open ? 20 : 1)
                .truncationMode(.tail)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            if !showAgent || instance == nil {
                Text(verbatim: open ? call.project : call.projectName)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .lineLimit(open ? 4 : 1)
                    .frame(width: 120, alignment: .leading)
                    .help(call.project)
            }
            outcome.frame(width: 80, alignment: .leading)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(highlight)
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .onTapGesture {
            if call.guardOutcome != nil, !call.guardEvent.isEmpty {
                window.open(.guarded, event: call.guardEvent)
            } else {
                toggle()
            }
        }
        .onAppear {
            // A call that arrived since the last refresh flashes once.
            guard fresh else { return }
            flash = 0.22
            withAnimation(.easeOut(duration: 1.6)) { flash = 0 }
        }
    }

    private var highlight: some View {
        ZStack {
            (call.guardOutcome == "block" ? Theme.flagged : Color.accentColor).opacity(flash)
            Color.primary.opacity(hovering ? 0.04 : 0)
        }
    }

    @ViewBuilder
    private var outcome: some View {
        if let guardOutcome = call.guardOutcome {
            OutcomeChip(outcome: guardOutcome).help(call.guardRule)
        } else {
            switch call.status {
            case "running": Text(verbatim: "Running").font(.callout).foregroundColor(.accentColor)
            case "failed": Text(verbatim: "Failed").font(.callout).foregroundColor(Theme.flagged)
            case "blocked": Text(verbatim: "Blocked").font(.callout).foregroundColor(Theme.flagged)
            case "allowed": Text(verbatim: "Allowed").font(.callout).foregroundStyle(.secondary)
            case "done": Text(verbatim: "Done").font(.callout).foregroundStyle(.secondary)
            default: Text(verbatim: "No answer").font(.callout).foregroundStyle(.secondary)
            }
        }
    }
}
