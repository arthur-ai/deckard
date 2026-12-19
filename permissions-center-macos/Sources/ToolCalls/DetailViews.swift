import AppKit
import SwiftUI
import ToolCallsCore

/// The guarded-action page: the list of guarded actions on the left, what
/// happened with the chosen one on the right, read by `collect.py --event`.
struct GuardedPage: View {
    @EnvironmentObject private var stats: StatsModel
    @EnvironmentObject private var window: WindowModel

    private var items: [GuardedItem] { stats.current?.guarded ?? [] }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Button {
                window.open(window.returnPage)
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: "chevron.left")
                    Text(verbatim: window.returnPage == .live ? "Tool calls"
                         : window.returnPage == .agent ? (AgentsModel.shared.agent(window.agentId)?.label ?? "Agents") : "Activity")
                }
                .font(.callout)
            }
            .buttonStyle(.link)

            TitleBlock(title: "Guarded actions", subtitle: subtitle)

            if items.isEmpty {
                Text(verbatim: "Nothing was blocked, asked about or flagged.")
                    .foregroundStyle(.secondary)
                    .card()
            } else {
                HStack(alignment: .top, spacing: 14) {
                    GuardedList(items: items)
                        .frame(width: 260)
                    GuardedDetailPanel()
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                }
            }
        }
        .onAppear { window.selectNewestIfNone() }
        .onChange(of: stats.current?.generatedAt) { _ in window.selectNewestIfNone() }
    }

    private var subtitle: String {
        let span = (stats.current?.hours ?? 24) > 24 ? "7 days" : "24 hours"
        return "Every tool call a rule stopped, paused or flagged in the last \(span). Pick one to see what happened."
    }
}

struct GuardedList: View {
    @EnvironmentObject private var window: WindowModel
    let items: [GuardedItem]

    var body: some View {
        VStack(spacing: 6) {
            ForEach(items) { item in
                GuardedListRow(item: item, selected: window.selectedID == item.id)
            }
        }
    }
}

struct GuardedListRow: View {
    @EnvironmentObject private var window: WindowModel
    @EnvironmentObject private var stats: StatsModel
    let item: GuardedItem
    let selected: Bool

    var body: some View {
        Button {
            window.select(item.id)
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    OutcomeChip(outcome: item.outcome)
                    Text(verbatim: Words.agentName(item.agent)).font(.callout.weight(.semibold)).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(verbatim: Fmt.shortStamp(item.ts, now: stats.current?.generatedAt ?? item.ts))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Text(verbatim: item.tool + " " + item.target)
                    .font(Theme.monoSmall)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                    .multilineTextAlignment(.leading)
            }
            .contentShape(Rectangle())
            .card(tint: selected ? Color.accentColor : nil, padding: 9)
        }
        .buttonStyle(.plain)
    }
}

/// What happened with the chosen action.
struct GuardedDetailPanel: View {
    @EnvironmentObject private var window: WindowModel

    var body: some View {
        Group {
            if let detail = window.detail, detail.event.id == window.selectedID {
                GuardedDetailContent(detail: detail)
            } else if !window.detailError.isEmpty {
                Text(verbatim: window.detailError)
                    .foregroundColor(.red)
                    .fixedSize(horizontal: false, vertical: true)
            } else if window.detailLoading {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(verbatim: "Reading the session log…").foregroundStyle(.secondary)
                }
            } else {
                Text(verbatim: "Pick an action to see what happened.").foregroundStyle(.secondary)
            }
        }
        .card(padding: 18)
    }
}

struct GuardedDetailContent: View {
    @EnvironmentObject private var stats: StatsModel
    let detail: EventDetail

    private var item: GuardedItem { detail.event }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    OutcomeChip(outcome: item.outcome)
                    Text(verbatim: Fmt.longStamp(item.ts, now: Int64(Date().timeIntervalSince1970 * 1000)))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                Text(verbatim: Words.heading(item))
                    .font(.title3.bold())
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                Text(verbatim: Words.explanation(item))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            HStack(alignment: .top, spacing: 12) {
                MatchedRuleCard(item: item)
                SessionCard(detail: detail)
            }

            toolCall
            AroundList(detail: detail)
            logRow
        }
    }

    private var toolCall: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: "The tool call").font(.headline)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: item.tool)
                if !detail.input.isEmpty {
                    Text(verbatim: detail.input)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .font(Theme.monoSmall)
            .textSelection(.enabled)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 6).fill(Color.black.opacity(0.25)))
        }
    }

    @ViewBuilder
    private var logRow: some View {
        if detail.logPath.isEmpty {
            Text(verbatim: "The session log for this action wasn't found.")
                .font(.callout)
                .foregroundStyle(.secondary)
        } else {
            HStack(spacing: 10) {
                Button("Open session log") {
                    _ = NSWorkspace.shared.open(URL(fileURLWithPath: detail.logPath))
                }
                Text(verbatim: detail.log)
                    .font(Theme.monoSmall)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
            }
        }
    }
}

struct MatchedRuleCard: View {
    @EnvironmentObject private var window: WindowModel
    let item: GuardedItem

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            SectionHeading("Matched rule")
            Text(verbatim: item.rule.displayName).font(.callout.weight(.semibold))
            Text(verbatim: "\(item.rule.pattern) → \(Words.actionName(item.rule.action))")
                .font(Theme.monoSmall)
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .truncationMode(.middle)
            if !item.rule.builtin {
                Button("Edit this rule") { window.open(.protected) }
                    .buttonStyle(.link)
                    .font(.caption)
                    .padding(.top, 2)
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .card(padding: 12)
    }
}

struct SessionCard: View {
    let detail: EventDetail

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            SectionHeading("Session")
            Text(verbatim: Words.agentName(detail.event.agent) + (detail.cwd.isEmpty ? "" : " in " + detail.cwd))
                .font(.callout.weight(.semibold))
                .lineLimit(2)
                .truncationMode(.middle)
            if let session = detail.session {
                Text(verbatim: sessionLine(session))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !detail.mode.isEmpty {
                Text(verbatim: "Permission mode: " + detail.mode)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .card(padding: 12)
    }

    private func sessionLine(_ session: SessionInfo) -> String {
        let actions = Fmt.plural(session.actions, "%1 action so far", "%1 actions so far")
        guard let started = session.started else { return actions }
        return "Started \(Fmt.hm(started)) · \(actions)"
    }
}

/// The tool calls and messages around the guarded call in its session.
struct AroundList: View {
    let detail: EventDetail

    var body: some View {
        if !detail.around.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: "Around it in the session").font(.headline)
                VStack(spacing: 2) {
                    ForEach(Array(detail.around.enumerated()), id: \.offset) { _, entry in
                        AroundRow(entry: entry, outcome: detail.event.outcome)
                    }
                }
            }
        }
    }
}

struct AroundRow: View {
    let entry: AroundEntry
    let outcome: String

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Text(verbatim: entry.ts.map { Fmt.hms($0) } ?? "")
                .font(Theme.monoSmall)
                .foregroundStyle(.secondary)
                .frame(width: 64, alignment: .leading)
            Text(verbatim: entry.kind == "message" ? "message" : entry.name)
                .font(Theme.monoSmall)
                .foregroundColor(nameColor)
                .lineLimit(1)
                .frame(width: 110, alignment: .leading)
            Text(verbatim: text)
                .font(.callout)
                .foregroundColor(entry.current ? Theme.flagged : Color.primary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 4).fill(entry.current ? Theme.flagged.opacity(0.12) : Color.clear))
    }

    private var nameColor: Color {
        if entry.kind == "message" { return Color.orange }
        return entry.current ? Theme.flagged : Color.secondary
    }

    private var text: String {
        let base = entry.kind == "message" ? "“" + entry.text + "”" : entry.text
        return entry.current ? base + " · " + Words.outcomeVerb(outcome) : base
    }
}
