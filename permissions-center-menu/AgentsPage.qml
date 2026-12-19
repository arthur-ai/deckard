import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// Every agent Deckard has seen: Claude Code and Codex sessions, their
// subagents, and runs of one agent by another, most recently active first.
// Click a row for that agent's page.
ColumnLayout {
  id: root
  required property var feed          // AgentsFeed
  signal openAgent(string id)

  property string agentFilter: "all"  // all | claude | codex
  property string kindFilter: "all"   // all | session | subagent | run
  property real now: Date.now()

  readonly property color fg: Commons.Color.foreground
  // Most recently active first. Showing every kind, each session is followed
  // by the agents it started (and theirs); filtered to one kind, a flat list.
  readonly property var rows: {
    var picked = feed.agents.filter(function(n) {
      return (root.agentFilter === "all" || n.agent === root.agentFilter) && (root.kindFilter === "all" || n.kind === root.kindFilter)
    }).sort(function(a, b) { return b.lastTs - a.lastTs })
    if (root.kindFilter !== "all") return picked
    var ids = {}, kids = {}, out = []
    picked.forEach(function(n) { ids[n.id] = true })
    picked.forEach(function(n) { if (n.parent && ids[n.parent]) (kids[n.parent] = kids[n.parent] || []).push(n) })
    function add(n, depth) {
      out.push(Object.assign({ depth: depth }, n))
      ;(kids[n.id] || []).forEach(function(k) { add(k, Math.min(depth + 1, 3)) })
    }
    picked.forEach(function(n) { if (!(n.parent && ids[n.parent])) add(n, 0) })
    return out
  }

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // "Last action" counts up while the page is open.
  Timer { interval: 15000; repeat: true; running: root.visible; onTriggered: root.now = Date.now() }
  onVisibleChanged: if (visible) now = Date.now()

  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function ago(ts) {
    var seconds = Math.max(0, Math.floor((root.now - ts) / 1000))
    if (seconds < 60) return strings.t("agents.ago.now")
    var minutes = Math.floor(seconds / 60)
    if (minutes < 60) return strings.tn("swarm.ago.min", minutes).arg(Commons.I18n.formatNumber(minutes))
    var hours = Math.floor(minutes / 60)
    if (hours < 48) return strings.tn("swarm.ago.hour", hours).arg(Commons.I18n.formatNumber(hours))
    var days = Math.floor(hours / 24)
    return strings.tn("agents.ago.day", days).arg(Commons.I18n.formatNumber(days))
  }
  function projectText(path) {
    var parts = path.replace(/\/+$/, "").split("/")
    return parts[parts.length - 1] || path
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
      Layout.preferredWidth: 0
      spacing: Style.space(2)
      Txt { text: strings.t("agents.title"); font.pixelSize: Style.font.display; font.bold: true }
      Txt {
        Layout.fillWidth: true
        Layout.preferredWidth: 0
        wrapMode: Text.Wrap
        opacity: 0.6
        font.pixelSize: Style.font.bodySmall
        text: root.feed.failed && !root.feed.loaded ? strings.t("error") : strings.t("agents.subtitle")
      }
    }
    Segmented {
      Layout.alignment: Qt.AlignTop
      options: [{ value: "24", label: strings.t("activity.24h") }, { value: "168", label: strings.t("activity.7d") }]
      value: String(root.feed.hours)
      onPicked: function(value) { root.feed.hours = Number(value) }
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
      options: [{ value: "all", label: strings.t("live.all") },
                { value: "session", label: strings.t("agents.sessions") },
                { value: "subagent", label: strings.t("agents.subagents") },
                { value: "run", label: strings.t("agents.runs") }]
      value: root.kindFilter
      onPicked: function(value) { root.kindFilter = value }
    }
    Item { Layout.fillWidth: true }
  }

  // ---- the table, laid out by hand from the card's width like CallTable.
  Card {
    id: card
    Layout.fillWidth: true
    implicitWidth: 0
    spacing: 0

    readonly property real tableWidth: Math.max(0, width - padding * 2)
    readonly property real gap: Style.space(12)
    TextMetrics { id: typeWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "Claude Code" }
    TextMetrics { id: callsWidth; font.family: Style.font.family; font.pixelSize: Style.font.caption; font.bold: true; text: "TOOL CALLS " }
    TextMetrics { id: statusWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "Finished" }
    TextMetrics { id: agoWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "23 hours ago" }
    // [x, width] of agent, type, tool calls, status, last action. Sessions
    // are named after their project folder, so there's no project column.
    readonly property var cols: {
      var t = tableWidth, g = gap
      var fixed = [0, Math.min(typeWidth.advanceWidth + 4, t * 0.16),
                   Math.min(callsWidth.advanceWidth + 8, t * 0.14), Math.min(statusWidth.advanceWidth + 4, t * 0.14),
                   Math.min(agoWidth.advanceWidth + 8, t * 0.2)]
      fixed[0] = Math.max(0, t - fixed.reduce(function(a, b) { return a + b }, 0) - g * 4)
      var out = [], x = 0
      for (var i = 0; i < fixed.length; i++) { out.push([x, fixed[i]]); x += fixed[i] + g }
      return out
    }

    Item {
      Layout.fillWidth: true
      Layout.bottomMargin: Style.space(8)
      implicitWidth: 0
      implicitHeight: headAgent.implicitHeight
      Head { id: headAgent; x: card.cols[0][0]; width: card.cols[0][1]; text: strings.t("col.agent") }
      Head { x: card.cols[1][0]; width: card.cols[1][1]; text: strings.t("agents.col.type") }
      Head { x: card.cols[2][0]; width: card.cols[2][1]; text: strings.t("agents.col.calls"); horizontalAlignment: Text.AlignRight }
      Head { x: card.cols[3][0]; width: card.cols[3][1]; text: strings.t("agents.col.status") }
      Head { x: card.cols[4][0]; width: card.cols[4][1]; text: strings.t("agents.col.last") }
    }
    Txt {
      visible: root.rows.length === 0
      Layout.topMargin: Style.space(8)
      Layout.fillWidth: true
      Layout.preferredWidth: 0
      wrapMode: Text.Wrap
      opacity: 0.6
      text: !root.feed.loaded ? "" : root.feed.agents.length === 0 ? strings.t("agents.none") : strings.t("live.noneFiltered")
    }
    Repeater {
      model: root.rows
      Item {
        id: row
        required property var modelData
        readonly property real pad: Style.space(8)
        Layout.fillWidth: true
        implicitWidth: 0
        implicitHeight: Math.max(nameCell.implicitHeight + (detailCell.visible ? detailCell.implicitHeight : 0), typeCell.implicitHeight) + pad * 2

        Rectangle { anchors.top: parent.top; width: parent.width; height: 1; color: Qt.alpha(root.fg, 0.07) }
        Rectangle { anchors.fill: parent; radius: Style.space(3); color: Qt.alpha(root.fg, 0.04); visible: rowArea.containsMouse }

        // A working agent's dot pulses.
        Rectangle {
          x: card.cols[0][0] + (row.modelData.depth || 0) * Style.space(14)
          y: row.pad + (nameCell.implicitHeight - height) / 2
          width: Style.space(8); height: Style.space(8); radius: width / 2
          color: root.agentColor(row.modelData.agent)
          opacity: row.modelData.active ? 1 : 0.55
          SequentialAnimation on opacity {
            running: row.modelData.active && root.visible
            loops: Animation.Infinite
            NumberAnimation { to: 0.3; duration: Style.duration(900); easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
          }
        }
        Txt {
          id: nameCell
          readonly property real indent: (row.modelData.depth || 0) * Style.space(14) + Style.space(16)
          x: card.cols[0][0] + indent; y: row.pad; width: Math.max(0, card.cols[0][1] - indent)
          elide: Text.ElideRight
          text: row.modelData.label
          font.pixelSize: Style.font.bodySmall
          font.bold: row.modelData.kind === "session"
        }
        Txt {
          id: detailCell
          visible: row.modelData.kind !== "session" || row.modelData.detail !== ""
          x: nameCell.x; y: row.pad + nameCell.implicitHeight; width: nameCell.width
          elide: Text.ElideRight
          text: row.modelData.kind === "session" ? row.modelData.detail
            : strings.t("swarm.kind." + row.modelData.kind) + (row.modelData.detail ? " · " + row.modelData.detail : "")
          opacity: 0.55
          font.pixelSize: Style.font.caption
        }
        Txt {
          id: typeCell
          x: card.cols[1][0]; y: row.pad; width: card.cols[1][1]
          elide: Text.ElideRight
          text: Owl.agentName(strings, row.modelData.agent)
          opacity: 0.8
          font.pixelSize: Style.font.bodySmall
        }
        Txt {
          x: card.cols[2][0]; y: row.pad; width: card.cols[2][1]
          horizontalAlignment: Text.AlignRight
          text: Commons.I18n.formatNumber(row.modelData.calls)
          font.pixelSize: Style.font.bodySmall
        }
        Txt {
          x: card.cols[3][0]; y: row.pad; width: card.cols[3][1]
          elide: Text.ElideRight
          text: row.modelData.active ? strings.t("swarm.status.working")
            : row.modelData.finished ? strings.t("swarm.status.finished") : strings.t("swarm.status.idle")
          color: row.modelData.active ? Commons.Color.accent : root.fg
          opacity: row.modelData.active ? 1 : 0.55
          font.pixelSize: Style.font.bodySmall
        }
        Txt {
          x: card.cols[4][0]; y: row.pad; width: card.cols[4][1]
          elide: Text.ElideRight
          text: root.ago(row.modelData.lastTs)
          font.pixelSize: Style.font.bodySmall
        }
        MouseArea {
          id: rowArea
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: root.openAgent(row.modelData.id)
        }
      }
    }
  }
}
