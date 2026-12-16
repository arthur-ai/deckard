import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// One row per agent: its mode, sandbox, what it may always do, and the file
// those come from. Values are read from the agent's own settings.
Card {
  id: root
  required property var agents
  spacing: Style.space(8)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function setting(perm, key) {
    var list = perm && perm.settings ? perm.settings : []
    for (var i = 0; i < list.length; i++) if (list[i].key === key) return list[i].value
    return ""
  }
  function modeOf(perm) {
    var mode = setting(perm, "mode") || setting(perm, "approval")
    return mode || ""
  }
  function modeText(mode) {
    if (!mode) return strings.t("perms.default")
    var key = "mode." + mode
    var label = strings.t(key)
    return label === key ? mode : label
  }
  function allowed(perm) {
    return (perm && perm.rules ? perm.rules : []).filter(function(r) { return r.decision === "allow" }).map(function(r) { return r.rule })
  }
  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }

  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }

  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Head { Layout.preferredWidth: root.width * 0.14; text: strings.t("col.agent") }
    Head { Layout.preferredWidth: root.width * 0.2; text: strings.t("col.mode") }
    Head { Layout.preferredWidth: root.width * 0.14; text: strings.t("col.sandbox") }
    Head { Layout.fillWidth: true; text: strings.t("col.allowed") }
    Head { Layout.preferredWidth: root.width * 0.2; text: strings.t("col.file") }
  }

  Repeater {
    model: root.agents
    ColumnLayout {
      id: row
      required property var modelData
      readonly property var perm: modelData.permissions
      readonly property string mode: root.modeOf(perm)
      readonly property string sandbox: root.setting(perm, "sandbox")
      readonly property var allow: root.allowed(perm)
      Layout.fillWidth: true
      spacing: Style.space(8)
      Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(Commons.Color.foreground, 0.08) }
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(12)
        RowLayout {
          Layout.preferredWidth: root.width * 0.14
          Layout.maximumWidth: root.width * 0.14
          spacing: Style.space(6)
          Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: root.agentColor(row.modelData.id) }
          Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: row.modelData.name; font.bold: true }
        }
        ColumnLayout {
          Layout.preferredWidth: root.width * 0.2
          spacing: 0
          Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: root.modeText(row.mode) }
          Txt { visible: row.mode !== ""; Layout.fillWidth: true; elide: Text.ElideRight; text: row.mode; opacity: 0.5; font.pixelSize: Style.font.caption }
        }
        Txt {
          Layout.preferredWidth: root.width * 0.14
          elide: Text.ElideRight
          text: row.sandbox === "" ? (row.modelData.id === "claude" ? strings.t("perms.off") : strings.t("perms.default")) : row.sandbox
          opacity: row.sandbox === "" ? 0.6 : 1
        }
        Txt {
          Layout.fillWidth: true
          elide: Text.ElideRight
          opacity: row.allow.length ? 1 : 0.6
          text: row.allow.length === 0 ? strings.t("perms.none")
            : row.allow.slice(0, 2).join(", ") + (row.allow.length > 2 ? "  " + strings.t("perms.more").arg(row.allow.length - 2) : "")
        }
        Txt {
          Layout.preferredWidth: root.width * 0.2
          elide: Text.ElideMiddle
          text: row.perm && row.perm.file ? row.perm.file : ""
          opacity: 0.6
          font.pixelSize: Style.font.bodySmall
        }
      }
    }
  }
}
