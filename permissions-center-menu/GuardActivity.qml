import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// What agent-guard stopped, asked about, or flagged for one agent in the
// last 24 hours, newest first. Targets are paths from the agent's own calls.
ColumnLayout {
  id: root

  required property var guard
  property color fg: Commons.Color.foreground
  property color accent: Commons.Color.accent
  property color urgent: Commons.Color.urgent

  readonly property int total: guard.block + guard.ask + guard.flag
  visible: total > 0
  spacing: Style.space(6)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function color(outcome) {
    return outcome === "block" ? root.urgent : outcome === "ask" ? root.fg : root.accent
  }

  component Label: Text {
    textFormat: Text.PlainText
    color: root.fg
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  Label {
    Layout.topMargin: Style.space(10)
    opacity: 0.75
    font.pixelSize: Style.font.bodySmall
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.6
    text: strings.t("guard.activity.title")
  }

  Label {
    Layout.fillWidth: true
    wrapMode: Text.Wrap
    text: [
      root.guard.block ? strings.tn("guard.activity.blocked", root.guard.block).arg(Commons.I18n.formatNumber(root.guard.block)) : "",
      root.guard.ask ? strings.tn("guard.activity.asked", root.guard.ask).arg(Commons.I18n.formatNumber(root.guard.ask)) : "",
      root.guard.flag ? strings.tn("guard.activity.flagged", root.guard.flag).arg(Commons.I18n.formatNumber(root.guard.flag)) : ""
    ].filter(function(s) { return s }).join(" · ")
  }

  Repeater {
    model: root.guard.recent
    RowLayout {
      required property var modelData
      Layout.fillWidth: true
      spacing: Style.space(8)
      Label {
        opacity: 0.55
        font.pixelSize: Style.font.caption
        text: new Date(modelData.ts).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), Locale.ShortFormat)
      }
      Rectangle {
        implicitWidth: Style.space(6)
        implicitHeight: Style.space(6)
        radius: width / 2
        color: root.color(modelData.outcome)
      }
      Label { text: modelData.tool; font.bold: true }
      Label {
        Layout.fillWidth: true
        elide: Text.ElideMiddle
        opacity: 0.8
        text: modelData.target
      }
    }
  }
}
