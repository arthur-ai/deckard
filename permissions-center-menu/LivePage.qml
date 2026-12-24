import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The window's first page: every tool call as it happens, newest first.
ColumnLayout {
  id: root
  required property var feed          // LiveFeed
  signal openGuarded(string eventId)

  property string agentFilter: "all"  // all | claude | codex | another agent's catalog id
  property string showFilter: "all"   // all | guarded
  property bool paused: false

  readonly property color fg: Commons.Color.foreground
  readonly property var rows: feed.calls.filter(function(c) {
    return (root.agentFilter === "all" || c.agent === root.agentFilter) && (root.showFilter === "all" || c.guard !== null)
  })

  // The other agents in the list, and the picked one even once its calls have
  // left it. Kept as text so a refresh doesn't disturb the open menu.
  property string pickedName: ""
  readonly property string othersText: {
    var names = {}
    if (["all", "claude", "codex"].indexOf(agentFilter) === -1) names[agentFilter] = pickedName
    feed.calls.forEach(function(c) { if (c.agentName) names[c.agent] = c.agentName })
    return JSON.stringify(Object.keys(names).sort().map(function(id) { return { value: id, label: names[id] } }))
  }
  readonly property var agentOptions: [{ value: "all", label: strings.t("live.allAgents") },
                                       { value: "claude", label: "Claude Code" },
                                       { value: "codex", label: "Codex" }].concat(JSON.parse(othersText))

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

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
        Layout.preferredWidth: 0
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
      options: root.agentOptions
      value: root.agentFilter
      onChanged: function(value) {
        root.pickedName = root.agentOptions.filter(function(o) { return o.value === value }).map(function(o) { return o.label })[0] || value
        root.agentFilter = value
      }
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

  CallTable {
    Layout.fillWidth: true
    rows: root.rows
    fresh: root.feed.fresh
    emptyText: root.feed.calls.length === 0 ? strings.t("live.none") : strings.t("live.noneFiltered")
    onOpenGuarded: function(eventId) { root.openGuarded(eventId) }
  }
}
