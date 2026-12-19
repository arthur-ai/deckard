import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// A row of buttons where one is selected: "24 hours | 7 days", "Block | Ask | Flag".
Rectangle {
  id: root
  property var options: []         // [{ value, label }]
  property string value: ""
  property color tone: Commons.Color.accent
  signal picked(string value)

  implicitWidth: row.implicitWidth + Style.space(4)
  implicitHeight: row.implicitHeight + Style.space(4)
  radius: Style.space(5)
  color: Qt.alpha(Commons.Color.foreground, 0.06)
  border.width: 1
  border.color: Qt.alpha(Commons.Color.foreground, 0.1)

  RowLayout {
    id: row
    anchors.centerIn: parent
    spacing: Style.space(2)
    Repeater {
      model: root.options
      Rectangle {
        required property var modelData
        readonly property bool chosen: modelData.value === root.value
        implicitWidth: label.implicitWidth + Style.space(16)
        implicitHeight: label.implicitHeight + Style.space(8)
        radius: Style.space(4)
        color: chosen ? Qt.alpha(root.tone, 0.85) : "transparent"
        Txt {
          id: label
          anchors.centerIn: parent
          text: modelData.label
          font.pixelSize: Style.font.bodySmall
          font.bold: chosen
          color: chosen ? Commons.Color.background : Commons.Color.foreground
        }
        MouseArea {
          anchors.fill: parent
          cursorShape: Qt.PointingHandCursor
          onClicked: if (!parent.chosen) root.picked(parent.modelData.value)
        }
      }
    }
  }
}
