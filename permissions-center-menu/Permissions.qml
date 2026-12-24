import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// One agent's permission setup, as collect.py read it from the agent's own
// config: its settings, its allow/ask/deny rules, and per-project trust or
// mode. Config values (on-request, workspace-write, acceptEdits) are shown as
// written, since they're what you'd type to change them.
ColumnLayout {
  id: root

  required property var permissions
  property color fg: Commons.Color.foreground
  property color accent: Commons.Color.accent
  property color urgent: Commons.Color.urgent

  spacing: Style.space(6)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function valueText(value) {
    if (value === "") return strings.t("perm.notSet")
    if (value === "on" || value === "off" || value === "yes") return strings.t("perm.value." + value)
    return value
  }

  function scopeText(scope) {
    if (scope === "user") return strings.t("perm.scope.user")
    if (scope === "managed") return strings.t("perm.scope.managed")
    return scope
  }

  function decisionColor(decision) {
    if (decision === "deny") return root.urgent
    if (decision === "allow") return root.accent
    return root.fg
  }

  component Label: Text {
    textFormat: Text.PlainText
    color: root.fg
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  component Heading: Label {
    Layout.topMargin: Style.space(6)
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.6
  }

  Heading {
    Layout.topMargin: Style.space(10)
    text: strings.t("perm.title")
    opacity: 0.75
    font.pixelSize: Style.font.bodySmall
  }

  // ---- settings
  Repeater {
    model: root.permissions.settings
    RowLayout {
      required property var modelData
      Layout.fillWidth: true
      spacing: Style.space(12)
      Label {
        Layout.preferredWidth: Style.space(120)
        opacity: 0.7
        elide: Text.ElideRight
        text: strings.t("perm.setting." + modelData.key)
      }
      Label {
        Layout.fillWidth: true
        elide: Text.ElideRight
        opacity: modelData.value === "" ? 0.5 : 1
        text: root.valueText(modelData.value)
      }
    }
  }

  // ---- rules
  Heading { visible: root.permissions.rules.length > 0; text: strings.tn("perm.rules", root.permissions.rules.length).arg(Commons.I18n.formatNumber(root.permissions.rules.length)) }

  Label {
    visible: root.permissions.rules.length === 0
    Layout.topMargin: Style.space(6)
    opacity: 0.5
    text: strings.t("perm.noRules")
  }

  Repeater {
    model: root.permissions.rules
    RowLayout {
      required property var modelData
      Layout.fillWidth: true
      spacing: Style.space(8)

      Rectangle {
        implicitWidth: chip.implicitWidth + Style.space(12)
        implicitHeight: chip.implicitHeight + Style.space(4)
        Layout.minimumWidth: Style.space(52)
        radius: Style.space(3)
        color: Qt.alpha(root.decisionColor(modelData.decision), 0.16)
        Label {
          id: chip
          anchors.centerIn: parent
          text: strings.t("perm.decision." + modelData.decision)
          color: root.decisionColor(modelData.decision)
          font.pixelSize: Style.font.caption
          font.bold: true
        }
      }
      Label {
        Layout.fillWidth: true
        elide: Text.ElideMiddle
        text: modelData.rule
      }
      Label {
        Layout.maximumWidth: Style.space(180)
        elide: Text.ElideLeft
        opacity: 0.5
        font.pixelSize: Style.font.caption
        text: root.scopeText(modelData.scope)
      }
    }
  }

  // ---- per-project trust (Codex) or mode overrides (Claude Code)
  Heading {
    visible: root.permissions.projects.length > 0
    text: strings.tn("perm.projects." + root.permissions.projectKey, root.permissions.projects.length)
      .arg(Commons.I18n.formatNumber(root.permissions.projects.length))
  }

  Repeater {
    model: root.permissions.projects
    RowLayout {
      required property var modelData
      Layout.fillWidth: true
      spacing: Style.space(12)
      Label {
        Layout.fillWidth: true
        elide: Text.ElideMiddle
        text: modelData.path
      }
      Label {
        opacity: 0.6
        font.pixelSize: Style.font.caption
        text: modelData.value
      }
    }
  }

  Label {
    visible: root.permissions.hooks > 0
    Layout.topMargin: Style.space(4)
    Layout.fillWidth: true
    wrapMode: Text.Wrap
    opacity: 0.7
    text: strings.tn("perm.hooks", root.permissions.hooks).arg(Commons.I18n.formatNumber(root.permissions.hooks))
  }
}
