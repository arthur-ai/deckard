import SwiftUI
import ToolCallsCore

/// The window's Govern page: describe what agents must stay away from, review
/// the changes Claude drafts from it, apply them, see and remove the live
/// rules, and add pre-made policies with a click. Mirrors ProtectedPage.qml
/// in the Omarchy plugin.
struct ProtectedPage: View {
    @EnvironmentObject private var model: GuardModel

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            header
            DescribeCard()
            if let proposal = model.status?.proposal {
                ReviewCard(proposal: proposal)
            }
            ActiveRulesTable()
            PremadePolicies()
            HStack(alignment: .top, spacing: 12) {
                InfoCard(title: "No AI at check time",
                         text: "Claude only drafts rules. Before every agent action, a fixed rule check decides, so it's fast and always gives the same answer.")
                InfoCard(title: "The guard guards itself",
                         text: "Agents can't turn Deckard off or rewrite its rules. Changes come only from this window.")
            }
            APIKeySection()
        }
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            TitleBlock(title: "Govern",
                       subtitle: "Say in plain English what agents should stay away from. Claude drafts the rules; nothing changes until you apply them.")
            Spacer()
            if model.status?.policy != nil {
                if model.actionRunning { ProgressView().controlSize(.small) }
                Button(model.enabled ? "Turn off" : "Turn on") {
                    model.run([model.enabled ? "off" : "on"])
                }
                .disabled(model.actionRunning)
            }
        }
    }
}

struct InfoCard: View {
    let title: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: title).font(.headline)
            Text(verbatim: text)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .card()
    }
}

// ------------------------------------------------------------------ describe

struct DescribeCard: View {
    @EnvironmentObject private var model: GuardModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: "Describe a change").font(.headline)
            editor
            HStack(alignment: .center) {
                Text(verbatim: "Try: “keep agents out of my SSH keys and my tax documents”")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                if model.status != nil && model.drafter == "api" && !model.venvReady {
                    if model.actionRunning { ProgressView().controlSize(.small) }
                    Button("Set up") { model.run(["setup"]) }
                        .disabled(model.actionRunning)
                        .help("Install Anthropic's Python SDK privately for this app")
                } else {
                    draftButton
                }
            }
            if model.status != nil && model.drafter == "api" && !model.venvReady {
                Text(verbatim: "Drafting with the API needs Anthropic's Python SDK, installed privately for this app. Or draft with Claude Code or Codex below.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if model.status != nil && !model.drafterReady {
                Text(verbatim: "\(drafterLabel(model.drafter)) isn't installed, or isn't on the PATH.")
                    .font(.caption)
                    .foregroundColor(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !model.error.isEmpty {
                Text(verbatim: model.error)
                    .foregroundColor(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .card()
    }

    private var draftButton: some View {
        Button {
            model.translate()
        } label: {
            HStack(spacing: 6) {
                if model.translating { ProgressView().controlSize(.small) }
                Text(verbatim: model.translating ? "Drafting…" : "Draft rule changes")
            }
        }
        .keyboardShortcut(.return, modifiers: .command)
        .help("⌘↩")
        .disabled(model.describeText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                  || model.busy || !model.drafterReady)
    }

    private var editor: some View {
        TextEditor(text: $model.describeText)
            .font(.body)
            .scrollContentBackground(.hidden)
            .padding(6)
            .disabled(model.translating || !model.drafterReady)
            .frame(height: 80)
            .background(RoundedRectangle(cornerRadius: 6).fill(Color.primary.opacity(0.04)))
            .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.primary.opacity(0.2)))
    }
}

// ------------------------------------------------------------------ review

struct ReviewCard: View {
    @EnvironmentObject private var model: GuardModel
    let proposal: GuardProposal

    private var rows: [ProposalRow] { RuleRows.proposal(proposal, live: model.liveRules) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(verbatim: Fmt.plural(rows.count, "Review %1 proposed change", "Review %1 proposed changes"))
                    .font(.headline)
                Spacer()
                Text(verbatim: "Not active yet").font(.caption).foregroundColor(.orange)
            }
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                ProposalRowView(row: row)
            }
            if !proposal.summary.isEmpty {
                Text(verbatim: proposal.summary)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(proposal.notes.enumerated()), id: \.offset) { _, note in
                Text(verbatim: "• " + note)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                if model.actionRunning { ProgressView().controlSize(.small) }
                Button("Discard") { model.run(["discard"]) }
                Button {
                    model.run(["apply"])
                } label: {
                    Text(verbatim: Fmt.plural(rows.count, "Apply %1 change", "Apply %1 changes"))
                }
                .buttonStyle(.borderedProminent)
            }
            .disabled(model.actionRunning)
        }
        .card(tint: .orange)
    }
}

struct ProposalRowView: View {
    @EnvironmentObject private var model: GuardModel
    let row: ProposalRow

    var body: some View {
        HStack(spacing: 12) {
            Chip(text: kindText, color: kindColor)
                .frame(width: 70, alignment: .leading)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text(verbatim: row.name)
                        .font(.callout.weight(.semibold))
                        .strikethrough(row.kind == .remove)
                        .lineLimit(1)
                    if let old = row.oldAction {
                        Text(verbatim: "· \(Words.actionName(old)) → \(Words.actionName(row.action))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    if row.access == "write" {
                        Text(verbatim: "· changes only").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Text(verbatim: row.pathsText)
                    .font(Theme.monoSmall)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
            Spacer(minLength: 8)
            control
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 6).fill(Color.primary.opacity(0.05)))
    }

    @ViewBuilder
    private var control: some View {
        if row.kind == .remove {
            Button("Keep this rule") { model.keepRules(indexes: row.removeIndexes) }
                .disabled(model.actionRunning)
        } else {
            Picker("", selection: actionBinding) {
                Text(verbatim: "Block").tag("block")
                Text(verbatim: "Ask").tag("ask")
                Text(verbatim: "Flag").tag("flag")
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: 170)
            .disabled(model.actionRunning)
        }
    }

    private var actionBinding: Binding<String> {
        Binding(
            get: { row.action },
            set: { action in
                if action != row.action { model.setProposalAction(ids: row.ids, action: action) }
            })
    }

    private var kindText: String {
        switch row.kind {
        case .add: return "ADD"
        case .change: return "CHANGE"
        case .remove: return "REMOVE"
        }
    }

    private var kindColor: Color {
        switch row.kind {
        case .add: return .green
        case .change: return .orange
        case .remove: return .red
        }
    }
}

// ------------------------------------------------------------------ active rules

struct ActiveRulesTable: View {
    @EnvironmentObject private var model: GuardModel
    @EnvironmentObject private var stats: StatsModel

    private var rows: [RuleRow] { RuleRows.group(model.liveRules) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: "Active rules · \(Fmt.number(rows.count))").font(.headline)
            VStack(spacing: 0) {
                TableHeader(columns: [("Rule", 200), ("Paths", nil), ("When touched", 110), ("Hits, 24 hours", 110), ("", 24)])
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    Divider()
                    ActiveRuleRow(row: row, hits: stats.stats?.hits(row.patterns) ?? 0)
                        .opacity(model.enabled ? 1 : 0.5)
                }
                Divider()
                OwlRuleRow(hits: stats.stats?.builtinHits ?? 0)
                    .opacity(model.enabled ? 1 : 0.5)
            }
            .card(padding: 0)
        }
    }
}

/// Pre-made policies: cards that put a set of rules in the review above.
struct PremadePolicies: View {
    @EnvironmentObject private var model: GuardModel

    var body: some View {
        let policies = model.status?.policies ?? []
        if !policies.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: "Pre-made policies").font(.headline)
                    Text(verbatim: "Add a set of rules with one click. They go into the review above first, so you can change any of them before you apply.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 12, alignment: .top), GridItem(.flexible(), spacing: 12, alignment: .top)],
                          alignment: .leading, spacing: 12) {
                    ForEach(policies) { PolicyCard(policy: $0) }
                }
            }
        }
    }
}

struct PolicyCard: View {
    @EnvironmentObject private var model: GuardModel
    let policy: PremadePolicy
    @State private var hovering = false

    private var canStage: Bool { ["none", "partial"].contains(policy.state) && !model.actionRunning }
    private var stateText: String {
        switch policy.state {
        case "added": return "Added"
        case "staged": return "In review"
        case "partial": return "Partly added"
        default: return ""
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(verbatim: policy.title).font(.callout.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if !stateText.isEmpty {
                    Text(verbatim: stateText).font(.caption.bold()).foregroundStyle(Color.accentColor)
                }
            }
            Text(verbatim: policy.description)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            HStack(spacing: 6) {
                ForEach(policy.actions, id: \.self) { OutcomeChip(outcome: $0) }
                Text(verbatim: Fmt.plural(policy.rules.count, "%1 path", "%1 paths"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                if ["added", "partial"].contains(policy.state) {
                    Button("Remove") { model.removePolicy(policy.id) }
                        .disabled(model.actionRunning)
                }
                if canStage {
                    Text(verbatim: policy.state == "partial" ? "Add the rest" : "Add")
                        .font(.callout.bold())
                        .foregroundStyle(Color.accentColor)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .card()
        .background(RoundedRectangle(cornerRadius: 8)
            .fill(Color.accentColor.opacity(["added", "staged"].contains(policy.state) ? 0.08 : hovering && canStage ? 0.05 : 0)))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .onTapGesture { if canStage { model.stagePolicy(policy.id) } }
        .help(policy.rules.map(\.pattern).joined(separator: "\n"))
    }
}

struct ActiveRuleRow: View {
    @EnvironmentObject private var model: GuardModel
    let row: RuleRow
    let hits: Int

    var body: some View {
        HStack(spacing: 12) {
            Text(verbatim: row.name)
                .font(.callout.weight(.semibold))
                .lineLimit(1)
                .frame(width: 200, alignment: .leading)
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: row.pathsText)
                    .font(Theme.monoSmall)
                    .lineLimit(2)
                    .truncationMode(.middle)
                if row.writeOnly {
                    Text(verbatim: "changes only").font(.caption).foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            OutcomeChip(outcome: row.action)
                .frame(width: 110, alignment: .leading)
            Text(verbatim: Fmt.number(hits))
                .foregroundColor(hits > 0 ? Theme.flagged : .secondary)
                .frame(width: 110, alignment: .leading)
            Button {
                model.removeRule(ids: row.ids)
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(.borderless)
            .disabled(model.actionRunning)
            .help("Remove this rule")
            .frame(width: 24)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }
}

/// The guard's own always-on rules, which can't be removed.
struct OwlRuleRow: View {
    let hits: Int

    var body: some View {
        HStack(spacing: 12) {
            HStack(spacing: 4) {
                Text(verbatim: "Deckard itself").font(.callout.weight(.semibold))
                Image(systemName: "lock.fill").font(.caption2).foregroundStyle(.secondary)
            }
            .frame(width: 200, alignment: .leading)
            Text(verbatim: "Deckard's rules, check and settings")
                .font(Theme.monoSmall)
                .frame(maxWidth: .infinity, alignment: .leading)
            OutcomeChip(outcome: "block")
                .frame(width: 110, alignment: .leading)
            Text(verbatim: Fmt.number(hits))
                .foregroundColor(hits > 0 ? Theme.flagged : .secondary)
                .frame(width: 110, alignment: .leading)
            Color.clear.frame(width: 24, height: 1)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .help("Always on: agents can't change the guard's rules, check or settings")
    }
}

// ------------------------------------------------------------------ drafting and API key

func drafterLabel(_ name: String) -> String {
    switch name {
    case "claude": return "Claude Code"
    case "codex": return "Codex"
    default: return "Anthropic API"
    }
}

struct APIKeySection: View {
    @EnvironmentObject private var model: GuardModel
    @FocusState private var keyFocused: Bool

    private var drafterChoice: Binding<String> {
        Binding(get: { model.drafter }, set: { model.setDrafter($0) })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: "Draft rules with").font(.headline)
                Spacer()
                if let status = model.status {
                    Picker("Draft rules with", selection: drafterChoice) {
                        ForEach(GuardStatus.drafterNames.filter { $0 == "api" || status.drafters[$0] == true }, id: \.self) { name in
                            Text(verbatim: drafterLabel(name)).tag(name)
                        }
                    }
                    .pickerStyle(.menu)
                    .labelsHidden()
                    .fixedSize()
                    .disabled(model.actionRunning)
                }
            }
            if let status = model.status, status.drafters["claude"] != true || status.drafters["codex"] != true {
                Text(verbatim: "Claude Code and Codex show up here when they're installed.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if model.drafter != "api" {
                Text(verbatim: "Uses \(drafterLabel(model.drafter)) as you're signed in to it, with no tools, so it only reads your description and current rules. No API key needed.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let status = model.status {
                Text(verbatim: "Anthropic API").font(.subheadline.weight(.semibold)).padding(.top, 4)
                if status.hasKey && !model.editingKey {
                    HStack {
                        Text(verbatim: "API key saved").foregroundStyle(.secondary)
                        Spacer()
                        Button("Change") {
                            model.editingKey = true
                            // The field appears in this update; focus it in the next.
                            DispatchQueue.main.async { keyFocused = true }
                        }
                        Button("Remove") { model.saveKey("") }
                    }
                }

                if !status.hasKey || model.editingKey {
                    HStack(spacing: 8) {
                        SecureField("Anthropic API key", text: $model.keyText)
                            .focused($keyFocused)
                            .onSubmit { model.saveKey(model.keyText) }
                        Button("Save") { model.saveKey(model.keyText) }
                            .disabled(model.keyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || model.keyRunning)
                    }
                }

                if !status.hasKey {
                    Text(verbatim: "Only used to draft rules from your description, never during tool calls. Without a key, a sign-in from ant auth login is used if there is one.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else {
                Text(verbatim: "Reading the guard's state…").foregroundStyle(.secondary)
            }
        }
        .card()
    }
}
