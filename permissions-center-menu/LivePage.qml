import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The window's first page: every tool call as it happens, newest first.
// New rows flash in; a guarded row opens its detail, any other row expands to
// show its whole command or path.
ColumnLayout {
  id: root
  required property var feed          // LiveFeed
  signal openGuarded(string eventId)

  property string agentFilter: "all"  // all | claude | codex
  property string showFilter: "all"   // all | guarded
  property bool paused: false
  property var expanded: ({})

  readonly property color fg: Commons.Color.foreground
  readonly property var rows: feed.calls.filter(function(c) {
    return (root.agentFilter === "all" || c.agent === root.agentFilter) && (root.showFilter === "all" || c.guard !== null)
  })

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function timeText(ts) {
    var d = new Date(ts)
    var time = d.toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), "HH:mm:ss")
    return d.toDateString() === new Date().toDateString() ? time
      : d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd") + " " + time
  }
  function toggle(id) {
    var e = Object.assign({}, root.expanded)
    if (e[id]) delete e[id]; else e[id] = true
    root.expanded = e
  }

  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }

  // ---- header
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    ColumnLayout {
      Layout.fillWidth: true
      spacing: Style.space(2)
      RowLayout {
        spacing: Style.space(10)
        Txt { text: strings.t("live.title"); font.pixelSize: Style.font.display; font.bold: true }
        // Live / paused indicator.
        RowLayout {
          spacing: Style.space(5)
          Rectangle {
            id: dot
            implicitWidth: Style.space(8)
            implicitHeight: Style.space(8)
            radius: width / 2
            color: root.paused ? Qt.alpha(root.fg, 0.4) : Commons.Color.accent
            SequentialAnimation on opacity {
              running: !root.paused && root.feed.active
              loops: Animation.Infinite
              NumberAnimation { to: 0.35; duration: Style.duration(900); easing.type: Easing.InOutSine }
              NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
            }
          }
          Txt {
            text: root.paused ? strings.t("live.paused") : strings.t("live.live")
            color: root.paused ? root.fg : Commons.Color.accent
            opacity: root.paused ? 0.6 : 1
            font.pixelSize: Style.font.bodySmall
            font.bold: true
          }
        }
      }
      Txt {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.6
        font.pixelSize: Style.font.bodySmall
        text: root.feed.failed && root.feed.calls.length === 0 ? strings.t("error") : strings.t("live.subtitle")
      }
    }
  }

  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Dropdown {
      Layout.preferredWidth: Math.max(Style.space(150), root.width * 0.18)
      showLabel: false
      options: [{ value: "all", label: strings.t("live.allAgents") },
                { value: "claude", label: "Claude Code" },
                { value: "codex", label: "Codex" }]
      value: root.agentFilter
      onChanged: function(value) { root.agentFilter = value }
    }
    Segmented {
      options: [{ value: "all", label: strings.t("live.all") }, { value: "guarded", label: strings.t("live.guarded") }]
      value: root.showFilter
      onPicked: function(value) { root.showFilter = value }
    }
    Button {
      text: root.paused ? strings.t("live.resume") : strings.t("live.pause")
      iconText: root.paused ? "󰐊" : "󰏤"
      bordered: true
      onClicked: root.paused = !root.paused
    }
    Item { Layout.fillWidth: true }
  }

  // ---- the table
  Card {
    Layout.fillWidth: true
    spacing: 0
    RowLayout {
      Layout.fillWidth: true
      Layout.bottomMargin: Style.space(8)
      spacing: Style.space(12)
      Head { Layout.preferredWidth: root.colTime; Layout.minimumWidth: root.colTime; Layout.maximumWidth: root.colTime; text: strings.t("col.time") }
      Head { Layout.preferredWidth: root.colAgent; Layout.minimumWidth: root.colAgent; Layout.maximumWidth: root.colAgent; text: strings.t("col.agent") }
      Head { Layout.preferredWidth: root.colTool; Layout.minimumWidth: root.colTool; Layout.maximumWidth: root.colTool; text: strings.t("live.col.tool") }
      Head { Layout.fillWidth: true; text: strings.t("live.col.what") }
      Head { Layout.preferredWidth: root.colProject; Layout.minimumWidth: root.colProject; Layout.maximumWidth: root.colProject; text: strings.t("live.col.project") }
      Head { Layout.preferredWidth: root.colOutcome; Layout.minimumWidth: root.colOutcome; Layout.maximumWidth: root.colOutcome; text: strings.t("col.outcome") }
    }
    Txt {
      visible: root.rows.length === 0
      Layout.topMargin: Style.space(8)
      opacity: 0.6
      text: root.feed.calls.length === 0 ? strings.t("live.none") : strings.t("live.noneFiltered")
    }
    Repeater {
      model: root.rows
      Item {
        id: row
        required property var modelData
        readonly property bool open: root.expanded[modelData.id] === true
        readonly property bool isFresh: root.feed.fresh[modelData.id] === true
        Layout.fillWidth: true
        implicitHeight: rowLayout.implicitHeight + Style.space(14)

        Rectangle { anchors.top: parent.top; width: parent.width; height: 1; color: Qt.alpha(root.fg, 0.07) }
        // A new row flashes in the accent colour and fades.
        Rectangle {
          anchors.fill: parent
          radius: Style.space(3)
          color: row.modelData.guard && row.modelData.guard.outcome === "block" ? Commons.Color.urgent : Commons.Color.accent
          opacity: 0
          Component.onCompleted: if (row.isFresh) flash.start()
          NumberAnimation on opacity { id: flash; running: false; from: 0.22; to: 0; duration: Style.duration(1600); easing.type: Easing.OutCubic }
        }
        Rectangle { anchors.fill: parent; radius: Style.space(3); color: Qt.alpha(root.fg, 0.04); visible: rowArea.containsMouse }

        RowLayout {
          id: rowLayout
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(12)
          Txt {
            Layout.preferredWidth: root.colTime; Layout.minimumWidth: root.colTime; Layout.maximumWidth: root.colTime
            Layout.alignment: Qt.AlignTop
            text: root.timeText(row.modelData.ts)
            opacity: 0.7
            font.pixelSize: Style.font.bodySmall
          }
          RowLayout {
            Layout.preferredWidth: root.colAgent; Layout.minimumWidth: root.colAgent; Layout.maximumWidth: root.colAgent
                        Layout.alignment: Qt.AlignTop
            spacing: Style.space(6)
            Rectangle { implicitWidth: Style.space(7); implicitHeight: Style.space(7); radius: Style.space(2); color: root.agentColor(row.modelData.agent) }
            Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: row.modelData.agent === "claude" ? "Claude" : Owl.agentName(strings, row.modelData.agent); font.pixelSize: Style.font.bodySmall }
          }
          Txt {
            Layout.preferredWidth: root.colTool; Layout.minimumWidth: root.colTool; Layout.maximumWidth: root.colTool
            Layout.alignment: Qt.AlignTop
            elide: Text.ElideRight
            text: root.toolText(row.modelData.tool)
            font.pixelSize: Style.font.bodySmall
            font.bold: true
          }
          Txt {
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignTop
            text: row.modelData.text
            elide: row.open ? Text.ElideNone : Text.ElideRight
            wrapMode: row.open ? Text.WrapAnywhere : Text.NoWrap
            maximumLineCount: row.open ? 20 : 1
            font.pixelSize: Style.font.bodySmall
            opacity: 0.85
          }
          Txt {
            Layout.preferredWidth: root.colProject; Layout.minimumWidth: root.colProject; Layout.maximumWidth: root.colProject
            Layout.alignment: Qt.AlignTop
            elide: Text.ElideRight
            text: row.open ? row.modelData.project : root.projectText(row.modelData.project)
            wrapMode: row.open ? Text.WrapAnywhere : Text.NoWrap
            opacity: 0.55
            font.pixelSize: Style.font.bodySmall
          }
          Item {
            Layout.preferredWidth: root.colOutcome; Layout.minimumWidth: root.colOutcome; Layout.maximumWidth: root.colOutcome
            Layout.alignment: Qt.AlignTop
            implicitHeight: Math.max(statusChip.implicitHeight, statusText.implicitHeight)
            Chip {
              id: statusChip
              visible: !!row.modelData.guard
              kind: row.modelData.guard ? row.modelData.guard.outcome : "block"
              label: row.modelData.guard ? Owl.actionLabel(strings, row.modelData.guard.outcome) : ""
            }
            Txt {
              id: statusText
              visible: !row.modelData.guard
              text: strings.t("live.status." + row.modelData.status)
              color: row.modelData.status === "failed" ? Commons.Color.urgent
                : row.modelData.status === "running" ? Commons.Color.accent : root.fg
              opacity: row.modelData.status === "done" || row.modelData.status === "unknown" ? 0.5 : 1
              font.pixelSize: Style.font.bodySmall
            }
          }
        }
        MouseArea {
          id: rowArea
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: {
            if (row.modelData.guard && row.modelData.guard.event) root.openGuarded(row.modelData.guard.event)
            else root.toggle(row.modelData.id)
          }
        }
      }
    }
  }
}
