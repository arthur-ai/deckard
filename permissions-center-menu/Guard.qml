import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// agent-guard: describe what agents must stay away from, review the rules
// Claude writes from it, apply them, and switch the guard on or off. Every
// change goes through guard/apply.py; the translation through
// guard/translate.py in the private venv. Text shown here comes from the
// policy file and the model's answer, so all of it is drawn as plain text.
ColumnLayout {
  id: root
  spacing: Style.space(8)

  property color fg: Commons.Color.foreground
  property color accent: Commons.Color.accent
  property color urgent: Commons.Color.urgent

  property var status: null        // apply.py status
  property string error: ""
  property bool translating: translateProc.running
  property bool busy: actionProc.running || keyProc.running || translating
  property string pendingDescription: ""
  property string pendingKey: ""
  property bool editingKey: false

  readonly property var policy: status ? status.policy : null
  readonly property var proposal: status ? status.proposed : null
  readonly property bool enabled: !!(status && status.enabled)
  readonly property string home: Quickshell.env("HOME")

  signal changed()                 // the live policy changed: refresh permissions

  function path(file) {
    var url = String(Qt.resolvedUrl("guard/" + file))
    return url.indexOf("file://") === 0 ? decodeURIComponent(url.slice(7)) : url
  }

  function refresh() { if (!statusProc.running) statusProc.running = true }

  function run(args) {
    if (actionProc.running) return
    root.error = ""
    actionProc.command = ["python3", "-I", path("apply.py")].concat(args)
    actionProc.running = true
  }

  function translate(description) {
    if (translateProc.running || description.trim() === "") return
    root.error = ""
    root.pendingDescription = JSON.stringify({ description: description.trim() })
    translateProc.running = true
  }

  function saveKey(key) {
    if (keyProc.running) return
    root.error = ""
    root.pendingKey = JSON.stringify({ key: key.trim() })
    keyProc.running = true
  }

  function parse(textOut) {
    try { return JSON.parse(textOut) } catch (e) { return { error: strings.t("guard.error.output") } }
  }

  function decisionColor(action) {
    return action === "block" || action === "remove" ? root.urgent : action === "ask" ? root.fg : root.accent
  }

  Component.onCompleted: refresh()

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  Process {
    id: statusProc
    command: ["python3", "-I", root.path("apply.py"), "status"]
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.error = String(result.error).slice(0, 300)
        else root.status = result
      }
    }
  }

  Process {
    id: actionProc
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.error = String(result.error).slice(0, 300)
        root.refresh()
        root.changed()
      }
    }
  }

  Process {
    id: translateProc
    command: [root.home + "/.local/share/agent-guard/venv/bin/python", "-I", root.path("translate.py")]
    stdinEnabled: true
    onRunningChanged: if (running && root.pendingDescription !== "") { write(root.pendingDescription + "\n"); root.pendingDescription = "" }
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.error = String(result.error).slice(0, 300)
        else describeField.text = ""
        root.refresh()
      }
    }
  }

  Process {
    id: keyProc
    command: ["python3", "-I", root.path("apply.py"), "set-key"]
    stdinEnabled: true
    onRunningChanged: if (running && root.pendingKey !== "") { write(root.pendingKey + "\n"); root.pendingKey = "" }
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var result = root.parse(text)
        if (result.error) root.error = String(result.error).slice(0, 300)
        else { keyField.text = ""; root.editingKey = false }
        root.refresh()
      }
    }
  }

  component Label: Text {
    textFormat: Text.PlainText
    color: root.fg
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  component Heading: Label {
    Layout.topMargin: Style.space(8)
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.6
  }

  component Chip: Rectangle {
    property string action: "block"
    implicitWidth: chipLabel.implicitWidth + Style.space(12)
    implicitHeight: chipLabel.implicitHeight + Style.space(4)
    Layout.minimumWidth: Style.space(52)
    radius: Style.space(3)
    color: Qt.alpha(root.decisionColor(action), 0.16)
    Label {
      id: chipLabel
      anchors.centerIn: parent
      text: strings.t("guard.action." + parent.action)
      color: root.decisionColor(parent.action)
      font.pixelSize: Style.font.caption
      font.bold: true
    }
  }

  component RuleRow: RowLayout {
    property var rule
    property bool removable: false
    property bool removing: false    // a proposal takes this rule away
    Layout.fillWidth: true
    spacing: Style.space(8)
    Chip { action: removing ? "remove" : rule.action }
    ColumnLayout {
      Layout.fillWidth: true
      spacing: 0
      Label { Layout.fillWidth: true; elide: Text.ElideMiddle; text: rule.pattern; font.strikeout: removing }
      Label {
        Layout.fillWidth: true
        elide: Text.ElideRight
        opacity: 0.55
        font.pixelSize: Style.font.caption
        text: (rule.access === "write" ? strings.t("guard.access.write") : strings.t("guard.access.any"))
          + (rule.reason ? " · " + rule.reason : "")
      }
    }
    Button {
      visible: removable
      iconText: "󰅖"
      tooltipText: strings.t("guard.removeRule")
      onClicked: root.run(["remove-rule", rule.id])
    }
  }

  // ---- header and on/off
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(10)
    Label {
      text: "󰒃"
      font.pixelSize: Style.font.heading
      color: root.enabled ? root.accent : root.fg
      opacity: root.enabled ? 1 : 0.5
    }
    ColumnLayout {
      Layout.fillWidth: true
      spacing: Style.space(2)
      Label { text: strings.t("guard.title"); font.pixelSize: Style.font.title; font.bold: true }
      Label {
        Layout.fillWidth: true
        elide: Text.ElideRight
        opacity: 0.6
        font.pixelSize: Style.font.caption
        text: !root.status ? ""
          : !root.policy ? strings.t("guard.state.none")
          : root.enabled
            ? strings.tn("guard.state.on", root.policy.rules.length).arg(Commons.I18n.formatNumber(root.policy.rules.length))
              .arg([root.status.hooks.claude ? "Claude Code" : "", root.status.hooks.codex ? "Codex" : ""].filter(function(s) { return s }).join(", "))
            : strings.t("guard.state.off")
      }
    }
    Button {
      visible: !!root.policy
      text: root.enabled ? strings.t("guard.turnOff") : strings.t("guard.turnOn")
      bordered: true
      iconSpinning: actionProc.running
      onClicked: root.run([root.enabled ? "off" : "on"])
    }
  }

  // ---- live rules
  Repeater {
    model: root.policy ? root.policy.rules : []
    RuleRow { required property var modelData; rule: modelData; removable: true; opacity: root.enabled ? 1 : 0.5 }
  }

  // ---- proposal waiting for review
  Rectangle {
    visible: !!root.proposal
    Layout.fillWidth: true
    Layout.topMargin: Style.space(6)
    implicitHeight: proposalColumn.implicitHeight + Style.space(24)
    radius: Style.space(6)
    color: Qt.alpha(root.accent, 0.07)
    border.width: 1
    border.color: Qt.alpha(root.accent, 0.35)

    ColumnLayout {
      id: proposalColumn
      anchors.fill: parent
      anchors.margins: Style.space(12)
      spacing: Style.space(8)

      Label { text: strings.t("guard.proposal.title"); font.bold: true }
      Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.75
        text: root.proposal ? root.proposal.summary : ""
      }
      Repeater {
        model: root.proposal ? root.proposal.rules : []
        RuleRow { required property var modelData; rule: modelData }
      }
      Repeater {
        model: root.proposal && Array.isArray(root.proposal.remove) ? root.proposal.remove : []
        RuleRow { required property var modelData; rule: modelData; removing: true; opacity: 0.75 }
      }
      Repeater {
        model: root.proposal ? root.proposal.notes : []
        Label {
          required property var modelData
          Layout.fillWidth: true
          wrapMode: Text.Wrap
          opacity: 0.7
          font.pixelSize: Style.font.bodySmall
          text: "• " + modelData
        }
      }
      Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.55
        font.pixelSize: Style.font.caption
        text: strings.t("guard.proposal.replaces")
        visible: !!root.policy
      }
      RowLayout {
        Layout.fillWidth: true
        Item { Layout.fillWidth: true }
        Button { text: strings.t("guard.discard"); onClicked: root.run(["discard"]) }
        Button { text: strings.t("guard.apply"); bordered: true; iconText: "󰄬"; onClicked: root.run(["apply"]) }
      }
    }
  }

  // ---- describe
  Heading { text: root.policy ? strings.t("guard.describe.again") : strings.t("guard.describe.first") }

  Rectangle {
    Layout.fillWidth: true
    implicitHeight: Math.max(Style.space(72), describeField.implicitHeight + Style.space(12))
    radius: Style.space(4)
    color: "transparent"
    border.width: 1
    border.color: describeField.activeFocus ? root.accent : Qt.alpha(root.fg, 0.25)

    TextArea {
      id: describeField
      anchors.fill: parent
      anchors.margins: Style.space(2)
      enabled: !root.translating && !!root.status && root.status.venvReady
      wrapMode: TextEdit.Wrap
      textFormat: TextEdit.PlainText
      color: root.fg
      placeholderText: strings.t("guard.describe.placeholder")
      placeholderTextColor: Qt.alpha(root.fg, 0.4)
      font.family: Style.font.family
      font.pixelSize: Style.font.body
      background: null
      Keys.onPressed: function(event) {
        if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && (event.modifiers & Qt.ControlModifier)) {
          root.translate(text); event.accepted = true
        }
      }
    }
  }

  RowLayout {
    Layout.fillWidth: true
    Label {
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      opacity: 0.55
      font.pixelSize: Style.font.caption
      text: root.translating ? strings.t("guard.translating") : strings.t("guard.describe.hint")
    }
    Button {
      text: strings.t("guard.translate")
      iconText: "󰗊"
      iconSpinning: root.translating
      bordered: true
      enabled: describeField.text.trim() !== "" && !root.busy && !!root.status && root.status.venvReady
      onClicked: root.translate(describeField.text)
    }
  }

  Label {
    visible: root.error !== ""
    Layout.fillWidth: true
    wrapMode: Text.Wrap
    color: root.urgent
    text: root.error
  }

  // ---- SDK and API key
  Heading { text: strings.t("guard.key.title") }

  RowLayout {
    Layout.fillWidth: true
    visible: !!root.status && !root.status.venvReady
    Label { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.75; text: strings.t("guard.setup.text") }
    Button { text: strings.t("guard.setup.button"); bordered: true; iconSpinning: actionProc.running; onClicked: root.run(["setup"]) }
  }

  RowLayout {
    Layout.fillWidth: true
    visible: !!root.status && root.status.hasKey && !root.editingKey
    Label { Layout.fillWidth: true; opacity: 0.75; text: strings.t("guard.key.saved") }
    Button { text: strings.t("guard.key.change"); onClicked: { root.editingKey = true; keyField.forceActiveFocus() } }
    Button { text: strings.t("guard.key.remove"); onClicked: root.saveKey("") }
  }

  RowLayout {
    Layout.fillWidth: true
    visible: !!root.status && (!root.status.hasKey || root.editingKey)
    spacing: Style.space(8)
    TextField {
      id: keyField
      Layout.fillWidth: true
      password: true
      placeholderText: strings.t("guard.key.placeholder")
      foreground: root.fg
      font.family: Style.font.family
      font.pixelSize: Style.font.body
      Keys.onReturnPressed: function(event) { root.saveKey(text); event.accepted = true }
      Keys.onEnterPressed: function(event) { root.saveKey(text); event.accepted = true }
    }
    Button { text: strings.t("guard.key.save"); bordered: true; enabled: keyField.text.trim() !== ""; onClicked: root.saveKey(keyField.text) }
  }

  Label {
    visible: !!root.status && !root.status.hasKey
    Layout.fillWidth: true
    wrapMode: Text.Wrap
    opacity: 0.55
    font.pixelSize: Style.font.caption
    text: strings.t("guard.key.hint")
  }
}
