import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The window's Govern page: describe a change, review what Claude drafted
// (per-row action, keep a rule it would remove), the active rules with their
// hits, pre-made policies to add with a click, and how rules get drafted.
// Changes go through GuardState.
ColumnLayout {
  id: root
  required property var guard        // GuardState
  required property var stats        // ToolStats, for rule hits
  property bool editingKey: false

  readonly property color fg: Commons.Color.foreground
  readonly property var proposalRows: Owl.proposalRows(guard.proposal, guard.policy)
  readonly property var ruleRows: Owl.groupRules(guard.rules)
  readonly property var ruleHits: stats.result ? stats.result.ruleHits : ({})
  readonly property int builtinHits: stats.result ? stats.result.builtinHits : 0
  readonly property bool ready: guard.drafterReady
  readonly property var policies: guard.status && Array.isArray(guard.status.policies) ? guard.status.policies : []
  readonly property var drafterOptions: ["api", "claude", "codex"]
    .filter(function(d) { return d === "api" || (root.guard.status && root.guard.status.drafters && root.guard.status.drafters[d]) })
    .map(function(d) { return { value: d, label: strings.t("drafter." + d) } })

  function focusDescribe() { describeField.forceActiveFocus() }
  // Scroll target from the detail page's "Edit this rule".
  property string highlightPattern: ""

  spacing: Style.space(18)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  Connections {
    target: root.guard
    function onTranslated() { describeField.text = "" }
    function onKeySaved() { root.editingKey = false; keyField.text = "" }
  }

  function errorText() {
    return root.guard.error === "output" ? strings.t("guard.error.output") : root.guard.error
  }
  function accessText(access) { return access === "write" ? strings.t("protected.changesOnly") : "" }

  component Heading: Txt { font.pixelSize: Style.font.title; font.bold: true }
  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }
  component Divider: Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(root.fg, 0.08) }

  // ---- header
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    ColumnLayout {
      Layout.fillWidth: true
      spacing: Style.space(2)
      Txt { text: strings.t("govern.title"); font.pixelSize: Style.font.display; font.bold: true }
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.bodySmall; text: strings.t("protected.subtitle") }
    }
    Button {
      visible: !!root.guard.status && (root.guard.enabled || root.guard.rules.length > 0)
      text: root.guard.enabled ? strings.t("guard.turnOff") : strings.t("guard.turnOn")
      bordered: true
      iconSpinning: root.guard.running
      enabled: !root.guard.busy
      onClicked: root.guard.run([root.guard.enabled ? "off" : "on"])
    }
  }

  // ---- describe a change
  Card {
    Layout.fillWidth: true
    spacing: Style.space(8)
    Head { text: strings.t("protected.describe") }
    Rectangle {
      Layout.fillWidth: true
      implicitHeight: Math.max(Style.space(64), describeField.implicitHeight + Style.space(12))
      radius: Style.space(4)
      color: "transparent"
      border.width: 1
      border.color: describeField.activeFocus ? Commons.Color.accent : Qt.alpha(root.fg, 0.25)
      TextArea {
        id: describeField
        anchors.fill: parent
        anchors.margins: Style.space(2)
        enabled: !root.guard.translating && root.ready
        wrapMode: TextEdit.Wrap
        textFormat: TextEdit.PlainText
        color: root.fg
        placeholderText: strings.t("protected.placeholder")
        placeholderTextColor: Qt.alpha(root.fg, 0.4)
        font.family: Style.font.family
        font.pixelSize: Style.font.body
        background: null
        Keys.onPressed: function(event) {
          if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && (event.modifiers & Qt.ControlModifier)) {
            root.guard.translate(text); event.accepted = true
          }
        }
      }
    }
    RowLayout {
      Layout.fillWidth: true
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.55; font.pixelSize: Style.font.caption; text: strings.t("protected.try") }
      Button {
        text: root.guard.translating ? strings.t("protected.drafting") : strings.t("protected.draft")
        iconText: "󰗊"
        iconSpinning: root.guard.translating
        bordered: true
        enabled: describeField.text.trim() !== "" && !root.guard.busy && root.ready
        onClicked: root.guard.translate(describeField.text)
      }
    }
    Txt { visible: root.guard.error !== ""; Layout.fillWidth: true; wrapMode: Text.Wrap; color: Commons.Color.urgent; text: root.errorText() }
    Txt {
      visible: !!root.guard.status && !root.ready
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      color: Commons.Color.warning
      font.pixelSize: Style.font.bodySmall
      text: root.guard.drafter === "api" ? strings.t("drafter.notReady.api") : strings.t("drafter.notReady.cli").arg(strings.t("drafter." + root.guard.drafter))
    }
  }

  // ---- review the draft
  Card {
    visible: root.proposalRows.length > 0
    Layout.fillWidth: true
    tinted: true
    tint: Commons.Color.warning
    spacing: Style.space(10)
    RowLayout {
      Layout.fillWidth: true
      Heading { Layout.fillWidth: true; text: strings.tn("protected.review", root.proposalRows.length).arg(root.proposalRows.length) }
      Txt { text: strings.t("protected.notActive"); color: Commons.Color.warning; font.pixelSize: Style.font.bodySmall; font.bold: true }
    }
    Txt {
      visible: !!root.guard.proposal && !!root.guard.proposal.summary
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      opacity: 0.8
      text: root.guard.proposal && root.guard.proposal.summary ? String(root.guard.proposal.summary).slice(0, 600) : ""
    }
    Repeater {
      model: root.proposalRows
      ColumnLayout {
        id: prow
        required property var modelData
        Layout.fillWidth: true
        spacing: Style.space(8)
        Divider {}
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(12)
          Item {
            Layout.preferredWidth: Style.space(72)
            Layout.alignment: Qt.AlignTop
            implicitHeight: kindChip.implicitHeight
            Chip { id: kindChip; kind: prow.modelData.kind; label: strings.t("protected.kind." + prow.modelData.kind) }
          }
          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(2)
            Txt {
              Layout.fillWidth: true
              elide: Text.ElideRight
              text: prow.modelData.name
              font.bold: true
              font.strikeout: prow.modelData.kind === "remove"
            }
            Repeater {
              model: prow.modelData.patterns
              Txt {
                required property string modelData
                Layout.fillWidth: true
                elide: Text.ElideMiddle
                text: modelData
                opacity: 0.75
                font.pixelSize: Style.font.bodySmall
                font.strikeout: prow.modelData.kind === "remove"
              }
            }
            Txt {
              visible: prow.modelData.kind === "change" && (prow.modelData.oldAction !== "" || prow.modelData.oldAccess !== "")
              opacity: 0.6
              font.pixelSize: Style.font.caption
              text: prow.modelData.oldAction !== ""
                ? strings.t("protected.arrow").arg(Owl.actionLabel(strings, prow.modelData.oldAction)).arg(Owl.actionLabel(strings, prow.modelData.action))
                : strings.t("protected.arrow").arg(strings.t("guard.access." + prow.modelData.oldAccess)).arg(strings.t("guard.access." + prow.modelData.access))
            }
            Txt {
              visible: prow.modelData.access === "write"
              opacity: 0.6
              font.pixelSize: Style.font.caption
              text: strings.t("protected.changesOnly")
            }
          }
          Segmented {
            visible: prow.modelData.kind !== "remove"
            Layout.alignment: Qt.AlignTop
            tone: prow.modelData.action === "block" ? Commons.Color.urgent : prow.modelData.action === "ask" ? Commons.Color.warning : Commons.Color.accent
            options: Owl.OUTCOMES.map(function(a) { return { value: a, label: Owl.actionLabel(strings, a) } })
            value: prow.modelData.action
            onPicked: function(value) { if (prow.modelData.ids.length) root.guard.run(["proposal-set", prow.modelData.ids.join(","), value]) }
          }
          Button {
            visible: prow.modelData.kind === "remove"
            Layout.alignment: Qt.AlignTop
            text: strings.t("protected.keep")
            bordered: true
            enabled: !root.guard.busy
            onClicked: root.guard.run(["proposal-keep", prow.modelData.indexes.join(",")])
          }
        }
      }
    }
    Repeater {
      model: root.guard.proposal && Array.isArray(root.guard.proposal.notes) ? root.guard.proposal.notes.slice(0, 6) : []
      Txt {
        required property var modelData
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.65
        font.pixelSize: Style.font.bodySmall
        text: "• " + String(modelData).slice(0, 400)
      }
    }
    Divider {}
    RowLayout {
      Layout.fillWidth: true
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.caption; text: strings.t("guard.proposal.replaces") }
      Button { text: strings.t("guard.discard"); enabled: !root.guard.busy; onClicked: root.guard.run(["discard"]) }
      Button {
        text: strings.tn("protected.applyN", root.proposalRows.length).arg(root.proposalRows.length)
        iconText: "󰄬"
        bordered: true
        enabled: !root.guard.busy
        onClicked: root.guard.run(["apply"])
      }
    }
  }

  // ---- active rules
  Heading { text: strings.t("protected.active").arg(root.ruleRows.length + 1) }
  Txt {
    visible: !!root.guard.status && !root.guard.enabled && root.guard.rules.length > 0
    Layout.fillWidth: true
    wrapMode: Text.Wrap
    color: Commons.Color.warning
    text: strings.t("protected.off")
  }
  Card {
    Layout.fillWidth: true
    spacing: Style.space(8)
    RowLayout {
      Layout.fillWidth: true
      spacing: Style.space(12)
      Head { Layout.preferredWidth: root.width * 0.24; text: strings.t("col.rule") }
      Head { Layout.fillWidth: true; text: strings.t("col.paths") }
      Head { Layout.preferredWidth: root.width * 0.11; text: strings.t("col.whenTouched") }
      Head { Layout.preferredWidth: root.width * 0.11; horizontalAlignment: Text.AlignRight; text: root.stats.hours === 168 ? strings.t("col.hits7") : strings.t("col.hits") }
      Item { Layout.preferredWidth: Style.space(28) }
    }
    Repeater {
      model: root.ruleRows
      ColumnLayout {
        id: rrow
        required property var modelData
        readonly property int hits: Owl.hits(modelData, root.ruleHits)
        readonly property bool highlighted: root.highlightPattern !== "" && modelData.patterns.indexOf(root.highlightPattern) !== -1
        Layout.fillWidth: true
        spacing: Style.space(8)
        Divider {}
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(12)
          Txt {
            Layout.preferredWidth: root.width * 0.24
            Layout.alignment: Qt.AlignTop
            elide: Text.ElideRight
            text: rrow.modelData.name
            font.bold: true
            color: rrow.highlighted ? Commons.Color.accent : root.fg
          }
          ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            Repeater {
              model: rrow.modelData.patterns
              Txt { required property string modelData; Layout.fillWidth: true; elide: Text.ElideMiddle; text: modelData; opacity: 0.8; font.pixelSize: Style.font.bodySmall }
            }
            Txt { visible: rrow.modelData.access === "write"; opacity: 0.55; font.pixelSize: Style.font.caption; text: strings.t("protected.changesOnly") }
          }
          Item {
            Layout.preferredWidth: root.width * 0.11
            Layout.alignment: Qt.AlignTop
            implicitHeight: actionChip.implicitHeight
            Chip { id: actionChip; kind: rrow.modelData.action; label: Owl.actionLabel(strings, rrow.modelData.action) }
          }
          Txt {
            Layout.preferredWidth: root.width * 0.11
            Layout.alignment: Qt.AlignTop
            horizontalAlignment: Text.AlignRight
            text: Commons.I18n.formatNumber(rrow.hits)
            opacity: rrow.hits ? 1 : 0.5
          }
          Button {
            Layout.preferredWidth: Style.space(28)
            Layout.alignment: Qt.AlignTop
            iconText: "󰆴"
            tooltipText: strings.t("guard.removeRule")
            enabled: !root.guard.busy && rrow.modelData.ids.length > 0
            onClicked: root.guard.run(["remove-rule", rrow.modelData.ids.join(",")])
          }
        }
      }
    }
    // The guard's built-in protection of itself, always on while the hook is.
    ColumnLayout {
      Layout.fillWidth: true
      spacing: Style.space(8)
      Divider {}
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(12)
        Txt { Layout.preferredWidth: root.width * 0.24; elide: Text.ElideRight; text: strings.t("protected.owl"); font.bold: true; opacity: 0.8 }
        Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: strings.t("protected.owlPaths"); opacity: 0.6; font.pixelSize: Style.font.bodySmall }
        Item {
          Layout.preferredWidth: root.width * 0.11
          implicitHeight: owlChip.implicitHeight
          Chip { id: owlChip; kind: "block"; label: Owl.actionLabel(strings, "block") }
        }
        Txt { Layout.preferredWidth: root.width * 0.11; horizontalAlignment: Text.AlignRight; text: Commons.I18n.formatNumber(root.builtinHits); opacity: root.builtinHits ? 1 : 0.5 }
        Item { Layout.preferredWidth: Style.space(28) }
      }
    }
    Txt { visible: root.ruleRows.length === 0; Layout.topMargin: Style.space(4); opacity: 0.6; text: strings.t("protected.noRules") }
  }

  // ---- pre-made policies: a click puts a set of rules in the review card above
  ColumnLayout {
    Layout.fillWidth: true
    visible: root.policies.length > 0
    spacing: Style.space(4)
    Heading { text: strings.t("policies.title") }
    Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.bodySmall; text: strings.t("policies.subtitle") }
  }
  GridLayout {
    id: policyGrid
    Layout.fillWidth: true
    visible: root.policies.length > 0
    columns: root.width > Style.space(460) ? 2 : 1
    columnSpacing: Style.space(12)
    rowSpacing: Style.space(12)
    Repeater {
      model: root.policies
      Card {
        id: pcard
        required property var modelData
        readonly property string pstate: modelData.state
        readonly property bool canStage: (pstate === "none" || pstate === "partial") && !root.guard.busy
        readonly property var actions: {
          var seen = []
          modelData.rules.forEach(function(r) { if (seen.indexOf(r.action) === -1) seen.push(r.action) })
          return seen
        }
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        Layout.fillHeight: true
        Layout.alignment: Qt.AlignTop
        tinted: pstate === "added" || pstate === "staged" || hover.containsMouse && canStage
        tint: Commons.Color.accent
        tintAlpha: pstate === "added" || pstate === "staged" ? 0.07 : hover.containsMouse && canStage ? 0.05 : 0.04
        spacing: Style.space(6)

        MouseArea {
          id: hover
          parent: pcard
          anchors.fill: parent
          z: -1
          hoverEnabled: true
          cursorShape: pcard.canStage ? Qt.PointingHandCursor : Qt.ArrowCursor
          onClicked: if (pcard.canStage) root.guard.run(["stage-policy", pcard.modelData.id])
        }

        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(8)
          Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; text: pcard.modelData.title; font.bold: true }
          Txt {
            visible: pcard.pstate !== "none"
            Layout.alignment: Qt.AlignTop
            color: Commons.Color.accent
            font.pixelSize: Style.font.caption
            font.bold: true
            text: pcard.pstate === "added" ? strings.t("policies.added")
              : pcard.pstate === "staged" ? strings.t("policies.staged") : strings.t("policies.partial")
          }
        }
        Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.7; font.pixelSize: Style.font.bodySmall; text: pcard.modelData.description }
        Item { Layout.fillHeight: true }
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(6)
          Repeater {
            model: pcard.actions
            Chip { required property string modelData; kind: modelData; label: Owl.actionLabel(strings, modelData) }
          }
          Txt {
            Layout.fillWidth: true
            elide: Text.ElideRight
            opacity: 0.55
            font.pixelSize: Style.font.caption
            text: strings.tn("policies.paths", pcard.modelData.rules.length).arg(pcard.modelData.rules.length)
          }
          Button {
            visible: pcard.pstate === "added" || pcard.pstate === "partial"
            text: strings.t("policies.remove")
            enabled: !root.guard.busy
            onClicked: root.guard.run(["remove-policy", pcard.modelData.id])
          }
          Txt {
            visible: pcard.canStage
            color: Commons.Color.accent
            font.pixelSize: Style.font.bodySmall
            font.bold: true
            text: pcard.pstate === "partial" ? strings.t("policies.addRest") : strings.t("policies.add")
          }
        }
      }
    }
  }

  // ---- how it works
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Card {
      Layout.fillWidth: true
      Layout.preferredWidth: 1
      Layout.fillHeight: true
      Txt { text: strings.t("protected.noAi"); font.bold: true }
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.7; font.pixelSize: Style.font.bodySmall; text: strings.t("protected.noAiText") }
    }
    Card {
      Layout.fillWidth: true
      Layout.preferredWidth: 1
      Layout.fillHeight: true
      Txt { text: strings.t("protected.self"); font.bold: true }
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.7; font.pixelSize: Style.font.bodySmall; text: strings.t("protected.selfText") }
    }
  }

  // ---- how rules get drafted, and the Anthropic API setup when that's the way
  Card {
    Layout.fillWidth: true
    spacing: Style.space(8)
    RowLayout {
      Layout.fillWidth: true
      spacing: Style.space(12)
      Heading { Layout.fillWidth: true; text: strings.t("drafter.title") }
      Dropdown {
        Layout.preferredWidth: Math.max(Style.space(160), root.width * 0.25)
        showLabel: false
        options: root.drafterOptions
        value: root.guard.drafter
        enabled: !root.guard.busy
        onChanged: function(value) { if (value !== root.guard.drafter) root.guard.run(["set-drafter", value]) }
      }
    }
    Txt {
      visible: root.guard.drafter !== "api"
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      opacity: 0.7
      font.pixelSize: Style.font.bodySmall
      text: strings.t("drafter.cliHint").arg(strings.t("drafter." + root.guard.drafter))
    }
    Txt {
      visible: root.drafterOptions.length < 3
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      opacity: 0.5
      font.pixelSize: Style.font.caption
      text: strings.t("drafter.missing")
    }
    Txt { visible: root.guard.drafter === "api"; Layout.topMargin: Style.space(4); text: strings.t("guard.key.title"); font.bold: true }
    RowLayout {
      Layout.fillWidth: true
      visible: root.guard.drafter === "api" && !!root.guard.status && !root.guard.status.venvReady
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.75; text: strings.t("guard.setup.text") }
      Button { text: strings.t("guard.setup.button"); bordered: true; iconSpinning: root.guard.running; onClicked: root.guard.run(["setup"]) }
    }
    RowLayout {
      Layout.fillWidth: true
      visible: root.guard.drafter === "api" && !!root.guard.status && root.guard.status.hasKey && !root.editingKey
      Txt { Layout.fillWidth: true; opacity: 0.75; text: strings.t("guard.key.saved") }
      Button { text: strings.t("guard.key.change"); onClicked: { root.editingKey = true; keyField.forceActiveFocus() } }
      Button { text: strings.t("guard.key.remove"); onClicked: root.guard.saveKey("") }
    }
    RowLayout {
      Layout.fillWidth: true
      visible: root.guard.drafter === "api" && !!root.guard.status && (!root.guard.status.hasKey || root.editingKey)
      spacing: Style.space(8)
      TextField {
        id: keyField
        Layout.fillWidth: true
        password: true
        placeholderText: strings.t("guard.key.placeholder")
        foreground: root.fg
        font.family: Style.font.family
        font.pixelSize: Style.font.body
        Keys.onReturnPressed: function(event) { root.guard.saveKey(text); event.accepted = true }
        Keys.onEnterPressed: function(event) { root.guard.saveKey(text); event.accepted = true }
      }
      Button { text: strings.t("guard.key.save"); bordered: true; enabled: keyField.text.trim() !== ""; onClicked: root.guard.saveKey(keyField.text) }
    }
    Txt { visible: root.guard.drafter === "api"; Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.55; font.pixelSize: Style.font.caption; text: strings.t("guard.key.hint") }
  }
}
