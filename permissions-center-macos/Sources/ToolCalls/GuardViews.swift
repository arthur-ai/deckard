import SwiftUI
import ToolCallsCore

/// agent-guard: describe what agents must stay away from, review the rules
/// Claude writes from it, apply them, and switch the guard on or off.
/// Mirrors Guard.qml in the Omarchy plugin.
struct GuardPanel: View {
    @EnvironmentObject private var model: GuardModel
    @FocusState private var keyFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            header

            // Live rules.
            if let policy = model.status?.policy {
                ForEach(Array(policy.rules.enumerated()), id: \.offset) { _, rule in
                    GuardRuleRow(rule: rule, onRemove: { model.run(["remove-rule", rule.id]) })
                        .opacity(model.enabled ? 1 : 0.5)
                }
            }

            // A proposal waiting for review.
            if let proposal = model.status?.proposal {
                ProposalBox(proposal: proposal, replaces: model.status?.policy != nil)
            }

            SectionHeading(model.status?.policy != nil ? "Describe new rules" : "Describe what to protect")
            describeEditor
            HStack(alignment: .top) {
                Text(verbatim: model.translating
                    ? "Asking Claude for rules…"
                    : "Claude turns this into rules you can review before anything is enforced. ⌘↩ to send.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button {
                    model.translate()
                } label: {
                    HStack(spacing: 6) {
                        if model.translating { ProgressView().controlSize(.small) }
                        Text(verbatim: "Write rules")
                    }
                }
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(model.describeText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                          || model.busy || !model.venvReady)
            }

            if !model.error.isEmpty {
                Text(verbatim: model.error)
                    .foregroundColor(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }

            apiSection
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: "lock.shield")
                .font(.title2)
                .foregroundColor(model.enabled ? .accentColor : .primary)
                .opacity(model.enabled ? 1 : 0.5)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: "Protected files").font(.title3.bold())
                Text(verbatim: model.stateText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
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

    private var describeEditor: some View {
        ZStack(alignment: .topLeading) {
            TextEditor(text: $model.describeText)
                .font(.body)
                .scrollContentBackground(.hidden)
                .padding(4)
                .disabled(model.translating || !model.venvReady)
            if model.describeText.isEmpty {
                Text(verbatim: "e.g. keep agents out of my SSH keys, .env files, and ~/Documents/Taxes")
                    .foregroundStyle(.tertiary)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .allowsHitTesting(false)
            }
        }
        .frame(height: 80)
        .overlay(RoundedRectangle(cornerRadius: 4).stroke(Color.primary.opacity(0.25)))
    }

    @ViewBuilder
    private var apiSection: some View {
        SectionHeading("Anthropic API")
        if let status = model.status {
            if !status.venvReady {
                HStack(alignment: .top) {
                    Text(verbatim: "Writing rules needs Anthropic's Python SDK, installed privately for this app.")
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    if model.actionRunning { ProgressView().controlSize(.small) }
                    Button("Set up") { model.run(["setup"]) }
                        .disabled(model.actionRunning)
                }
            }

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
                Text(verbatim: "Only used to write rules from your description, never during tool calls. Without a key, a sign-in from ant auth login is used if there is one.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

struct GuardRuleRow: View {
    let rule: GuardRule
    var onRemove: (() -> Void)? = nil
    var removing = false    // a proposal takes this rule away

    var body: some View {
        HStack(spacing: 8) {
            Chip(text: removing ? "Remove" : actionName, color: Theme.outcomeColor(removing ? "block" : rule.action))
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: rule.pattern).strikethrough(removing).lineLimit(1).truncationMode(.middle)
                Text(verbatim: (rule.access == "write" ? "changes only" : "reading and changes")
                     + (rule.reason.isEmpty ? "" : " · " + rule.reason))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
            if let onRemove = onRemove {
                Button(action: onRemove) { Image(systemName: "xmark") }
                    .buttonStyle(.borderless)
                    .help("Remove this rule")
            }
        }
    }

    private var actionName: String {
        switch rule.action {
        case "ask": return "Ask"
        case "flag": return "Flag"
        default: return "Block"
        }
    }
}

struct ProposalBox: View {
    @EnvironmentObject private var model: GuardModel
    let proposal: GuardProposal
    let replaces: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: "Proposed rules").bold()
            Text(verbatim: proposal.summary)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(Array(proposal.rules.enumerated()), id: \.offset) { _, rule in
                GuardRuleRow(rule: rule)
            }
            ForEach(Array(proposal.removals.enumerated()), id: \.offset) { _, rule in
                GuardRuleRow(rule: rule, removing: true)
                    .opacity(0.75)
            }
            ForEach(Array(proposal.notes.enumerated()), id: \.offset) { _, note in
                Text(verbatim: "• " + note)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if replaces {
                Text(verbatim: "Applying adds these to your current rules and takes away the ones marked Remove. A rule for a path that already has one replaces it.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            HStack {
                Spacer()
                Button("Discard") { model.run(["discard"]) }
                Button("Apply") { model.run(["apply"]) }
                    .buttonStyle(.borderedProminent)
            }
            .disabled(model.actionRunning)
        }
        .padding(12)
        .background(Color.accentColor.opacity(0.07))
        .overlay(RoundedRectangle(cornerRadius: 6).stroke(Color.accentColor.opacity(0.35)))
        .clipShape(RoundedRectangle(cornerRadius: 6))
        .padding(.top, 6)
    }
}
