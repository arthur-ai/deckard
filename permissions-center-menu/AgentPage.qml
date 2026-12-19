import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// One agent: what it is at the top (type, model, project, who started it,
// its subagents, times and counts), then its own tool calls, live.
ColumnLayout {
  id: root
  required property var agents        // AgentsFeed
  required property var feed          // LiveFeed set to this agent
  property string agentId: ""
  signal back()
  signal openAgent(string id)
  signal openGuarded(string eventId)

  property string showFilter: "all"   // all | guarded
  property bool paused: false
  property real now: Date.now()

  readonly property color fg: Commons.Color.foreground
  readonly property var agent: agents.find(agentId) || ({ id: agentId, agent: "other", kind: "session", label: "", detail: "",
                                                          model: "", project: "", parent: "", firstTs: 0, lastTs: 0,
                                                          calls: 0, messages: 0, active: false, finished: false })
  readonly property var parentAgent: agent.parent ? agents.find(agent.parent) : null
  readonly property var children: agents.agents.filter(function(n) { return n.parent === root.agentId })
                                               .sort(function(a, b) { return a.firstTs - b.firstTs })
  readonly property var rows: feed.calls.filter(function(c) { return root.showFilter === "all" || c.guard !== null })

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  Timer { interval: 15000; repeat: true; running: root.visible; onTriggered: root.now = Date.now() }
  onVisibleChanged: if (visible) now = Date.now()
  onAgentIdChanged: { showFilter = "all"; paused = false }

  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function clock(ts) {
    if (!ts) return "—"
    var d = new Date(ts)
    var time = d.toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), "HH:mm")
    return d.toDateString() === new Date().toDateString() ? time
      : d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd d MMM") + " " + time
  }
  function ago(ts) {
    if (!ts) return "—"
    var seconds = Math.max(0, Math.floor((root.now - ts) / 1000))
    if (seconds < 60) return strings.t("agents.ago.now")
    var minutes = Math.floor(seconds / 60)
    if (minutes < 60) return strings.tn("swarm.ago.min", minutes).arg(Commons.I18n.formatNumber(minutes))
    var hours = Math.floor(minutes / 60)
    if (hours < 48) return strings.tn("swarm.ago.hour", hours).arg(Commons.I18n.formatNumber(hours))
    var days = Math.floor(hours / 24)
    return strings.tn("agents.ago.day", days).arg(Commons.I18n.formatNumber(days))
  }
  function status(n) {
    return n.active ? strings.t("swarm.status.working") : n.finished ? strings.t("swarm.status.finished") : strings.t("swarm.status.idle")
  }

  // A small labelled value in the info card.
  component Fact: ColumnLayout {
    property string label: ""
    property string value: ""
    property bool link: false
    signal activated()
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    spacing: Style.space(2)
    Txt {
      text: parent.label
      opacity: 0.55
      font.pixelSize: Style.font.caption
      font.bold: true
      font.capitalization: Font.AllUppercase
      font.letterSpacing: 0.5
    }
    Txt {
      Layout.fillWidth: true
      Layout.preferredWidth: 0
      text: parent.value
      wrapMode: Text.WrapAnywhere
      maximumLineCount: 3
      elide: Text.ElideRight
      color: parent.link ? Commons.Color.accent : root.fg
      font.pixelSize: Style.font.bodySmall
      MouseArea {
        anchors.fill: parent
        enabled: parent.parent.link
        cursorShape: Qt.PointingHandCursor
        onClicked: parent.parent.activated()
      }
    }
  }

  Txt {
    text: "‹ " + strings.t("agents.title")
    color: Commons.Color.accent
    font.pixelSize: Style.font.bodySmall
    MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.back() }
  }

  // ---- who it is
  Card {
    Layout.fillWidth: true
    implicitWidth: 0
    spacing: Style.space(10)

    RowLayout {
      Layout.fillWidth: true
      spacing: Style.space(10)
      Rectangle {
        implicitWidth: Style.space(12)
        implicitHeight: Style.space(12)
        radius: width / 2
        color: root.agentColor(root.agent.agent)
        SequentialAnimation on opacity {
          running: root.agent.active && root.visible
          loops: Animation.Infinite
          NumberAnimation { to: 0.3; duration: Style.duration(900); easing.type: Easing.InOutSine }
          NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
        }
      }
      Txt {
        Layout.fillWidth: true
        Layout.preferredWidth: 0
        elide: Text.ElideRight
        text: root.agent.label || strings.t("agents.unknown")
        font.pixelSize: Style.font.display
        font.bold: true
      }
      Txt {
        text: root.status(root.agent)
        color: root.agent.active ? Commons.Color.accent : root.fg
        opacity: root.agent.active ? 1 : 0.6
        font.bold: root.agent.active
      }
    }
    Txt {
      Layout.fillWidth: true
      Layout.preferredWidth: 0
      wrapMode: Text.Wrap
      opacity: 0.7
      text: Owl.agentName(strings, root.agent.agent) + " " + strings.t("agents.kind." + root.agent.kind)
            + (root.agent.detail ? " · " + root.agent.detail : "")
    }
    GridLayout {
      Layout.fillWidth: true
      Layout.topMargin: Style.space(4)
      columns: 4
      columnSpacing: Style.space(16)
      rowSpacing: Style.space(12)
      Fact { label: strings.t("agents.col.last"); value: root.ago(root.agent.lastTs) }
      Fact { label: strings.t("swarm.started"); value: root.clock(root.agent.firstTs) }
      Fact { label: strings.t("agents.col.calls"); value: Commons.I18n.formatNumber(root.agent.calls) }
      Fact { label: strings.t("swarm.messages"); value: Commons.I18n.formatNumber(root.agent.messages) }
      Fact { visible: root.agent.model !== ""; label: strings.t("swarm.model"); value: root.agent.model }
      Fact { visible: root.agent.project !== ""; Layout.columnSpan: 2; label: strings.t("swarm.project"); value: root.agent.project }
      Fact {
        visible: !!root.parentAgent
        label: strings.t("agents.startedBy")
        value: root.parentAgent ? root.parentAgent.label : ""
        link: true
        onActivated: root.openAgent(root.agent.parent)
      }
    }
    // Its subagents and runs, each a link to its own page.
    ColumnLayout {
      visible: root.children.length > 0
      Layout.fillWidth: true
      spacing: Style.space(4)
      Txt {
        text: strings.tn("agents.started", root.children.length).arg(Commons.I18n.formatNumber(root.children.length))
        opacity: 0.55
        font.pixelSize: Style.font.caption
        font.bold: true
        font.capitalization: Font.AllUppercase
        font.letterSpacing: 0.5
      }
      Flow {
        Layout.fillWidth: true
        spacing: Style.space(6)
        Repeater {
          model: root.children.slice(0, 40)
          Rectangle {
            required property var modelData
            width: chipRow.implicitWidth + Style.space(14)
            height: chipRow.implicitHeight + Style.space(6)
            radius: height / 2
            color: chipArea.containsMouse ? Qt.alpha(root.fg, 0.1) : Qt.alpha(root.fg, 0.05)
            border.width: 1
            border.color: Qt.alpha(root.fg, 0.12)
            Row {
              id: chipRow
              anchors.centerIn: parent
              spacing: Style.space(6)
              Rectangle {
                anchors.verticalCenter: parent.verticalCenter
                width: Style.space(7); height: Style.space(7); radius: width / 2
                color: root.agentColor(modelData.agent)
                opacity: modelData.active ? 1 : 0.55
              }
              Txt { text: modelData.label; font.pixelSize: Style.font.caption }
            }
            MouseArea { id: chipArea; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.openAgent(modelData.id) }
          }
        }
      }
    }
  }

  // ---- its tool calls
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Txt { text: strings.t("agents.calls"); font.pixelSize: Style.font.title; font.bold: true }
    RowLayout {
      spacing: Style.space(5)
      Rectangle {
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
    Item { Layout.fillWidth: true }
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
  }

  CallTable {
    Layout.fillWidth: true
    showAgent: false
    rows: root.rows
    fresh: root.feed.fresh
    emptyText: root.agent.kind === "run" ? strings.t("agents.noLog")
      : root.feed.calls.length === 0 ? strings.t("agents.noCalls") : strings.t("live.noneFiltered")
    onOpenGuarded: function(eventId) { root.openGuarded(eventId) }
  }
}
