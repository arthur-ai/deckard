import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// An outcome or change label: BLOCK, ASK, FLAG, ADD, CHANGE, REMOVE.
Rectangle {
  id: root
  property string kind: "block"
  property string label: ""
  readonly property color tone: kind === "block" || kind === "remove" ? Commons.Color.urgent
    : kind === "ask" || kind === "change" ? Commons.Color.warning : Commons.Color.accent

  implicitWidth: chipText.implicitWidth + Style.space(12)
  implicitHeight: chipText.implicitHeight + Style.space(4)
  Layout.alignment: Qt.AlignTop
  radius: Style.space(3)
  color: kind === "block" ? Qt.alpha(tone, 0.85) : Qt.alpha(tone, 0.14)
  border.width: kind === "block" ? 0 : 1
  border.color: Qt.alpha(tone, 0.6)

  Txt {
    id: chipText
    anchors.centerIn: parent
    text: root.label.toUpperCase()
    color: root.kind === "block" ? Commons.Color.background : root.tone
    font.pixelSize: Style.font.caption
    font.bold: true
    font.letterSpacing: 0.4
  }
}
