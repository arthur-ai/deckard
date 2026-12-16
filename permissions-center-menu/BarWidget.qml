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

  // Opens the window on a page: "activity", "protected", or "guarded" with an event id.
  function openWindow(page, eventId) {
    root.popupOpen = false
    var payload = { page: page || "activity" }
    if (eventId) payload.event = eventId
    if (root.bar && root.bar.shell && typeof root.bar.shell.summon === "function")
      root.bar.shell.summon("thomas.tool-calls", JSON.stringify(payload))
  }

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  ToolStats { id: toolStats }
  GuardState { id: guard }

  // Re-reading the logs takes ~100 ms; every five minutes keeps the count
  // fresh without the widget doing anything noticeable.
  Timer {
    interval: 5 * 60 * 1000
    running: true
    repeat: true
    triggeredOnStart: true
    onTriggered: toolStats.refresh()
  }

  onPopupOpenChanged: if (popupOpen) { toolStats.refresh(); guard.refresh() }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    // Just the owl, in an icon-sized slot; the count is in the tooltip. The
    // label is a space that keeps the button visible and is never seen.
    text: "\u2003"
    labelVisible: false
    fixedWidth: root.bar && root.bar.vertical ? -1 : Style.bar.iconSlot
    dimmed: toolStats.result !== null && toolStats.total === 0
    tooltipText: root.popupOpen ? "" : strings.tn("tooltip", toolStats.total).arg(Commons.I18n.formatNumber(toolStats.total))
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.MiddleButton) root.openWindow("activity")
      else root.popupOpen = !root.popupOpen
    }

    // The owl, in the bar's foreground colour: a black outline brightened to
    // white and tinted, the way the notification toasts tint one-colour icons.
    Image {
      id: owl
      readonly property real size: Style.bar.iconCanvas
      width: size * 91 / 96
      height: size
      anchors.centerIn: parent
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
  }

  PopupCard {
    id: popup
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.popupOpen
    contentWidth: popup.fittedContentWidth(Style.space(340))
    contentHeight: popup.fittedContentHeight(column.implicitHeight)

    PopupContent {
      id: column
      width: parent.width
      stats: toolStats
      guardState: guard
      onOpenWindow: function(page, eventId) { root.openWindow(page, eventId) }
    }
  }
}
