import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Detached view: a floating window with each agent's hour-by-hour activity
// and every tool it called in the last 24 hours. Opened from the popup card
// (or by middle-clicking the bar widget) through the shell's panel loader.
Item {
  id: root

  property var shell: null
  property bool closingFromHost: false

  function open(payloadJson) {
    closingFromHost = false
    window.visible = true
    stats.refresh()
    guardRefresh.restart()
    Qt.callLater(function() { keys.forceActiveFocus() })
  }

  function close() {
    closingFromHost = true
    window.visible = false
    closingFromHost = false
  }

  function requestClose() {
    if (root.shell && typeof root.shell.hide === "function") root.shell.hide("thomas.tool-calls")
    else window.visible = false
  }

  readonly property color fg: Commons.Color.foreground
  readonly property color bg: Commons.Color.background
  readonly property color accent: Commons.Color.accent
  // Calls agent-guard blocked, asked about or flagged: the theme's red.
  readonly property color flagged: Commons.Color.urgent

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  ToolStats { id: stats }

  // The guard panel lives inside the window's tree; poke it after open.
  Timer { id: guardRefresh; interval: 1; onTriggered: if (guardLoader) guardLoader.refresh() }
  property var guardLoader: null

  // Live while the window is up, idle while it's hidden.
  Timer {
    interval: 60 * 1000
    running: window.visible
    repeat: true
    onTriggered: stats.refresh()
  }

  component Label: Text {
    textFormat: Text.PlainText
    color: root.fg
    font.family: Style.font.family
    font.pixelSize: Style.font.body
  }

  FloatingWindow {
    id: window
    // Fixed, untranslated: ~/.config/hypr/hyprland.lua floats it by this title.
    title: "Agent tool calls"
    color: root.bg
    implicitWidth: 620
    implicitHeight: 900
    minimumSize: Qt.size(420, 360)

    onVisibleChanged: {
      if (!visible && !root.closingFromHost && root.shell && typeof root.shell.hide === "function")
        root.shell.hide("thomas.tool-calls")
    }

    Item {
      id: keys
      anchors.fill: parent
      focus: true
      Keys.onPressed: function(event) {
        if (event.key === Qt.Key_Escape || event.key === Qt.Key_Q) { root.requestClose(); event.accepted = true }
        else if (event.key === Qt.Key_R) { stats.refresh(); if (root.guardLoader) root.guardLoader.refresh(); event.accepted = true }
        else if (event.key === Qt.Key_PageDown || event.key === Qt.Key_End || event.key === Qt.Key_PageUp || event.key === Qt.Key_Home) {
          var bar = scroll.ScrollBar.vertical
          var step = event.key === Qt.Key_PageDown ? bar.size * 0.9 : event.key === Qt.Key_PageUp ? -bar.size * 0.9 : event.key === Qt.Key_End ? 1 : -1
          bar.position = Math.max(0, Math.min(1 - bar.size, bar.position + step))
          event.accepted = true
        }
      }

      ScrollView {
        id: scroll
        anchors.fill: parent
        anchors.margins: Style.space(20)
        contentWidth: availableWidth
        clip: true

        ColumnLayout {
          width: scroll.availableWidth
          spacing: Style.space(20)

          // ---- header
          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(12)

            ColumnLayout {
              Layout.fillWidth: true
              spacing: Style.space(2)
              Label {
                text: strings.t("title")
                font.pixelSize: Style.font.heading
                font.bold: true
              }
              Label {
                Layout.fillWidth: true
                elide: Text.ElideRight
                opacity: 0.6
                font.pixelSize: Style.font.caption
                text: stats.result
                  ? strings.t("updated").arg(new Date(stats.result.generatedAt).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), Locale.ShortFormat))
                  : (stats.failed ? strings.t("error") : "")
              }
            }

            Label {
              text: Commons.I18n.formatNumber(stats.total)
              font.pixelSize: Style.font.displayLarge
              font.bold: true
              color: root.accent
            }

            Button {
              iconText: "󰑐"
              iconSpinning: stats.loading
              tooltipText: strings.t("refresh")
              onClicked: stats.refresh()
            }
          }

          // ---- agent-guard
          Rectangle {
            Layout.fillWidth: true
            implicitHeight: 1
            color: Qt.alpha(root.fg, 0.12)
          }

          Guard {
            id: guard
            Layout.fillWidth: true
            Component.onCompleted: root.guardLoader = guard
            onChanged: stats.refresh()
          }

          // ---- one section per agent
          Repeater {
            model: stats.agents

            ColumnLayout {
              id: agentSection
              required property var modelData
              readonly property int maxHour: Math.max.apply(null, modelData.hourly.concat([1]))
              readonly property int maxTool: modelData.tools.length > 0 ? modelData.tools[0].count : 1

              Layout.fillWidth: true
              spacing: Style.space(10)

              Rectangle {
                Layout.fillWidth: true
                implicitHeight: 1
                color: Qt.alpha(root.fg, 0.12)
              }

              RowLayout {
                Layout.fillWidth: true
                Label {
                  Layout.fillWidth: true
                  elide: Text.ElideRight
                  text: modelData.name
                  font.pixelSize: Style.font.title
                  font.bold: true
                }
                Label {
                  visible: modelData.sessions > 0
                  opacity: 0.6
                  text: strings.tn("sessions", modelData.sessions).arg(Commons.I18n.formatNumber(modelData.sessions))
                }
                Label {
                  text: Commons.I18n.formatNumber(modelData.total)
                  font.pixelSize: Style.font.title
                  font.bold: true
                }
              }

              // 24 hourly columns, oldest first.
              Item {
                Layout.fillWidth: true
                implicitHeight: Style.space(44)
                visible: modelData.total > 0

                Row {
                  id: hours
                  anchors.fill: parent
                  spacing: Style.space(2)
                  readonly property real barWidth: (width - spacing * 23) / 24

                  Repeater {
                    model: agentSection.modelData.hourly
                    Item {
                      required property int modelData
                      required property int index
                      readonly property int flaggedCount: agentSection.modelData.flaggedHourly[index]
                      width: hours.barWidth
                      height: hours.height
                      Rectangle {
                        id: column
                        anchors.bottom: parent.bottom
                        width: parent.width
                        radius: Style.space(2)
                        height: modelData > 0 ? Math.max(Style.space(2), parent.height * modelData / agentSection.maxHour) : Style.space(1)
                        color: modelData > 0 ? root.accent : Qt.alpha(root.fg, 0.15)
                        Behavior on height { NumberAnimation { duration: Style.duration(180); easing.type: Easing.OutCubic } }

                        // The hour's flagged share, at the top of the column.
                        Rectangle {
                          anchors.top: parent.top
                          width: parent.width
                          radius: parent.radius
                          visible: flaggedCount > 0
                          height: modelData > 0 ? Math.max(Style.space(2), parent.height * flaggedCount / modelData) : 0
                          color: root.flagged
                        }
                      }
                    }
                  }
                }
              }

              RowLayout {
                Layout.fillWidth: true
                visible: modelData.total > 0
                Label { text: strings.t("hoursAgo"); opacity: 0.5; font.pixelSize: Style.font.caption }
                Item { Layout.fillWidth: true }
                Label { text: strings.t("now"); opacity: 0.5; font.pixelSize: Style.font.caption }
              }

              Label {
                visible: modelData.total === 0
                opacity: 0.6
                text: strings.t("none")
              }

              // Tool breakdown.
              ColumnLayout {
                Layout.fillWidth: true
                spacing: Style.space(2)
                visible: modelData.total > 0

              Repeater {
                model: agentSection.modelData.tools

                Item {
                  required property var modelData
                  Layout.fillWidth: true
                  implicitHeight: Style.space(22)

                  Rectangle {
                    anchors.verticalCenter: parent.verticalCenter
                    x: LayoutMirroring.enabled ? parent.width - width : 0
                    height: parent.height - Style.space(4)
                    radius: Style.space(3)
                    width: parent.width * modelData.count / agentSection.maxTool
                    color: Qt.alpha(root.accent, 0.18)

                    // This tool's flagged share, at the bar's end.
                    Rectangle {
                      anchors.right: parent.right
                      anchors.top: parent.top
                      anchors.bottom: parent.bottom
                      radius: parent.radius
                      visible: modelData.flagged > 0
                      width: modelData.count > 0 ? Math.max(Style.space(4), parent.width * modelData.flagged / modelData.count) : 0
                      color: Qt.alpha(root.flagged, 0.55)
                    }
                  }
                  Label {
                    anchors.verticalCenter: parent.verticalCenter
                    anchors.left: parent.left
                    anchors.leftMargin: Style.space(8)
                    anchors.right: countLabel.left
                    anchors.rightMargin: Style.space(8)
                    elide: Text.ElideRight
                    text: modelData.name
                  }
                  Label {
                    id: countLabel
                    anchors.verticalCenter: parent.verticalCenter
                    anchors.right: parent.right
                    anchors.rightMargin: Style.space(8)
                    text: Commons.I18n.formatNumber(modelData.count)
                  }
                }
              }

              }

              Label {
                visible: modelData.otherTools > 0
                opacity: 0.6
                text: strings.tn("otherTools", modelData.otherTools).arg(Commons.I18n.formatNumber(modelData.otherTools))
              }

              GuardActivity {
                Layout.fillWidth: true
                guard: agentSection.modelData.guard || ({ block: 0, ask: 0, flag: 0, recent: [] })
              }

              Permissions {
                Layout.fillWidth: true
                visible: agentSection.modelData.permissions !== null
                permissions: agentSection.modelData.permissions || ({ settings: [], rules: [], projects: [], projectKey: "mode", hooks: 0 })
              }
            }
          }
        }
      }
    }
  }
}
