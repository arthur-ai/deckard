import QtQuick
import QtQuick.Effects
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui

BarWidget {
  id: root
  moduleName: "thomas.tool-calls"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  property bool popupOpen: false
  function close() { popupOpen = false }

  readonly property int maxAgentTotal: {
    var m = 0
    for (var i = 0; i < stats.agents.length; i++) m = Math.max(m, stats.agents[i].total)
    return m
  }

  function openWindow() {
    root.popupOpen = false
    if (root.bar && root.bar.shell && typeof root.bar.shell.summon === "function")
      root.bar.shell.summon("thomas.tool-calls", "{}")
  }

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  ToolStats { id: stats }

  // Re-reading the logs takes ~100 ms; every five minutes keeps the count
  // fresh without the widget doing anything noticeable.
  Timer {
    interval: 5 * 60 * 1000
    running: true
    repeat: true
    triggeredOnStart: true
    onTriggered: stats.refresh()
  }

  onPopupOpenChanged: if (popupOpen) stats.refresh()

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    // An em space holds the owl's place in the label; the owl is drawn over it.
    text: "\u2003 " + (stats.result ? Commons.I18n.formatNumber(stats.total) : "–")
    dimmed: stats.result !== null && stats.total === 0
    tooltipText: root.popupOpen ? "" : strings.tn("tooltip", stats.total).arg(Commons.I18n.formatNumber(stats.total))
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.MiddleButton) root.openWindow()
      else root.popupOpen = !root.popupOpen
    }

    // The owl, in the bar's foreground colour: a black outline brightened to
    // white and tinted, the way the notification toasts tint one-colour icons.
    Image {
      id: owl
      readonly property real size: Style.bar.iconCanvas
      width: size * 91 / 96
      height: size
      x: (button.width - button.labelWidth) / 2 + (owlSlot.advanceWidth - width) / 2
      anchors.verticalCenter: parent.verticalCenter
      source: Qt.resolvedUrl("owl.svg")
      sourceSize.width: width * 2
      sourceSize.height: height * 2
      fillMode: Image.PreserveAspectFit
      smooth: true
      scale: button.pressScale
      layer.enabled: true
      layer.effect: MultiEffect {
        brightness: 1.0
        colorization: 1.0
        colorizationColor: button.foreground
      }
    }
    TextMetrics { id: owlSlot; text: "\u2003"; font.family: button.fontFamily; font.pixelSize: button.fontSize }
  }

  PopupCard {
    id: popup
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.popupOpen
    contentWidth: popup.fittedContentWidth(Style.space(260))
    contentHeight: popup.fittedContentHeight(column.implicitHeight)

    ColumnLayout {
      id: column
      width: parent.width
      spacing: Style.space(8)

      Text {
        textFormat: Text.PlainText
        text: strings.t("title")
        color: Commons.Color.popups.text
        font.family: Style.font.family
        font.pixelSize: Style.font.subtitle
        font.bold: true
      }

      Text {
        visible: stats.failed && !stats.result
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        text: strings.t("error")
        color: Commons.Color.popups.text
        font.family: Style.font.family
        font.pixelSize: Style.font.body
      }

      Repeater {
        model: stats.agents

        ColumnLayout {
          required property var modelData
          Layout.fillWidth: true
          spacing: Style.space(3)

          RowLayout {
            Layout.fillWidth: true
            Text {
              Layout.fillWidth: true
              elide: Text.ElideRight
              textFormat: Text.PlainText
              text: modelData.name
              color: Commons.Color.popups.text
              font.family: Style.font.family
              font.pixelSize: Style.font.body
            }
            Text {
              textFormat: Text.PlainText
              text: Commons.I18n.formatNumber(modelData.total)
              color: Commons.Color.popups.text
              font.family: Style.font.family
              font.pixelSize: Style.font.body
              font.bold: true
            }
          }

          Rectangle {
            Layout.fillWidth: true
            implicitHeight: Style.space(4)
            radius: height / 2
            color: Qt.alpha(Commons.Color.popups.text, 0.12)

            Rectangle {
              height: parent.height
              radius: parent.radius
              width: root.maxAgentTotal > 0 ? Math.max(modelData.total > 0 ? height : 0, parent.width * modelData.total / root.maxAgentTotal) : 0
              color: Commons.Color.accent
              Behavior on width { NumberAnimation { duration: Style.duration(180); easing.type: Easing.OutCubic } }

              // Calls agent-guard blocked, asked about or flagged, in red at the bar's end.
              Rectangle {
                anchors.right: parent.right
                height: parent.height
                radius: parent.radius
                visible: modelData.flagged > 0
                width: modelData.total > 0 ? Math.max(height, parent.width * modelData.flagged / modelData.total) : 0
                color: Commons.Color.urgent
              }
            }
          }
        }
      }

      Item { implicitHeight: Style.space(2) }

      RowLayout {
        Layout.fillWidth: true
        Text {
          Layout.fillWidth: true
          elide: Text.ElideRight
          textFormat: Text.PlainText
          text: stats.result
            ? strings.t("updated").arg(new Date(stats.result.generatedAt).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), Locale.ShortFormat))
            : ""
          color: Qt.alpha(Commons.Color.popups.text, 0.6)
          font.family: Style.font.family
          font.pixelSize: Style.font.caption
        }
        Button {
          text: strings.t("openWindow")
          iconText: "󰏌"
          foreground: Commons.Color.popups.text
          bordered: true
          onClicked: root.openWindow()
        }
      }
    }
  }
}
