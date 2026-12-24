import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons

// A bordered panel; content goes in a column with padding. `tint` colours it.
Rectangle {
  id: root
  default property alias content: column.data
  property bool tinted: false      // coloured by `tint` rather than neutral
  property color tint: Commons.Color.foreground
  property real tintAlpha: tinted ? 0.08 : 0.04
  property real padding: Style.space(14)
  property alias spacing: column.spacing

  implicitHeight: column.implicitHeight + padding * 2
  implicitWidth: column.implicitWidth + padding * 2
  radius: Style.space(6)
  color: Qt.alpha(tint, tintAlpha)
  border.width: 1
  border.color: Qt.alpha(tint, tinted ? 0.4 : 0.12)

  ColumnLayout {
    id: column
    anchors.fill: parent
    anchors.margins: root.padding
    spacing: Style.space(8)
  }
}
