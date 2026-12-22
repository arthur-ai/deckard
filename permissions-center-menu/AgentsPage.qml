import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The agent harnesses Deckard watches (Claude Code, Codex and the agents the
// guard is in), one row each with how many instances are running now. Click a row for its instances. Below
// them, the other agents a scan found on this machine, to put the guard in.
ColumnLayout {
  id: root
  required property var feed          // AgentsFeed
  required property var discover      // DiscoverFeed
  required property var guard         // GuardState
  signal openHarness(string id)

  property real now: Date.now()

  readonly property color fg: Commons.Color.foreground
  readonly property var governed: Owl.governed(guard.agents, discover.result ? discover.result.agents : [])
  readonly property var rows: ["claude", "codex"].concat(governed).map(function(id) { return Owl.harness(id, root.feed.agents) })
    .sort(function(a, b) { return b.running - a.running || b.lastTs - a.lastTs || root.order(a.id) - root.order(b.id) })

  // Harnesses with nothing to sort by: Claude Code, Codex, then the others by id.
  function order(id) { return ["claude", "codex"].concat(governed).indexOf(id) }

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // "Last action" counts up while the page is open.
  Timer { interval: 15000; repeat: true; running: root.visible; onTriggered: root.now = Date.now() }
  onVisibleChanged: if (visible) now = Date.now()

  function agentColor(id) { return Owl.agentColor(id, Commons.Color) }
  function number(n) { return Commons.I18n.formatNumber(n) }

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
    Txt { Layout.fillWidth: true; text: strings.t("agents.title"); font.pixelSize: Style.font.display; font.bold: true }
    Button {
      Layout.alignment: Qt.AlignTop
      text: strings.t(root.discover.scanning ? "discover.scanning" : "discover.button")
      iconText: "󰑐"
      iconSpinning: root.discover.scanning
      tooltipText: strings.t("discover.tooltip")
      bordered: true
      enabled: !root.discover.scanning
      onClicked: root.discover.scan()
    }
    Segmented {
      Layout.alignment: Qt.AlignTop
      options: [{ value: "24", label: strings.t("activity.24h") }, { value: "168", label: strings.t("activity.7d") }]
      value: String(root.feed.hours)
      onPicked: function(value) { root.feed.hours = Number(value) }
    }
  }
  Txt {
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    Layout.topMargin: -Style.space(12)
    wrapMode: Text.Wrap
    opacity: 0.6
    font.pixelSize: Style.font.bodySmall
    text: root.feed.failed && !root.feed.loaded ? strings.t("error") : strings.t("agents.subtitle")
  }

  // ---- the table, laid out by hand from the card's width like CallTable.
  Card {
    id: card
    Layout.fillWidth: true
    implicitWidth: 0
    spacing: 0

    readonly property real tableWidth: Math.max(0, width - padding * 2)
    readonly property real gap: Style.space(12)
    TextMetrics { id: callsWidth; font.family: Style.font.family; font.pixelSize: Style.font.caption; font.bold: true; font.letterSpacing: 0.5; text: "TOOL CALLS " }
    TextMetrics { id: agoWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "23 hours ago" }
    // [x, width] of harness, running, sessions, tool calls, last action.
    readonly property var cols: {
      var t = tableWidth, g = gap, n = Math.min(callsWidth.advanceWidth + 6, t * 0.14)
      var fixed = [0, n, n, n, Math.min(agoWidth.advanceWidth + 8, t * 0.2)]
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
      Repeater {
        model: ["agents.col.running", "agents.sessions", "agents.col.calls"]
        Head {
          required property string modelData
          required property int index
          x: card.cols[index + 1][0]; width: card.cols[index + 1][1]
          horizontalAlignment: Text.AlignRight
          text: strings.t(modelData)
        }
      }
      Head { x: card.cols[4][0]; width: card.cols[4][1]; text: strings.t("agents.col.last") }
    }
    Repeater {
      model: root.feed.loaded ? root.rows : []
      Item {
        id: row
        required property var modelData
        readonly property var about: root.guard.agents[modelData.id] || null
        readonly property real pad: Style.space(10)
        Layout.fillWidth: true
        implicitWidth: 0
        implicitHeight: nameCell.implicitHeight + detailCell.implicitHeight + pad * 2

        Rectangle { anchors.top: parent.top; width: parent.width; height: 1; color: Qt.alpha(root.fg, 0.07) }
        Rectangle { anchors.fill: parent; radius: Style.space(3); color: Qt.alpha(root.fg, 0.04); visible: rowArea.containsMouse }

        // The dot pulses while any instance works.
        Rectangle {
          x: card.cols[0][0]
          y: row.pad + (nameCell.implicitHeight - height) / 2
          width: Style.space(8); height: Style.space(8); radius: width / 2
          color: root.agentColor(row.modelData.id)
          opacity: row.modelData.running ? 1 : 0.4
          SequentialAnimation on opacity {
            running: row.modelData.working > 0 && root.visible
            loops: Animation.Infinite
            NumberAnimation { to: 0.3; duration: Style.duration(900); easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
          }
        }
        Txt {
          id: nameCell
          x: card.cols[0][0] + Style.space(16); y: row.pad; width: Math.max(0, card.cols[0][1] - Style.space(16))
          elide: Text.ElideRight
          text: row.about ? row.about.name : Owl.agentName(strings, row.modelData.id)
          font.bold: true
        }
        Txt {
          id: detailCell
          x: nameCell.x; y: row.pad + nameCell.implicitHeight; width: nameCell.width
          elide: Text.ElideRight
          readonly property bool alert: !!row.about && ["unfinished", "broken"].indexOf(row.about.state) !== -1
          text: alert ? strings.t("govern.state." + row.about.state)
            : row.about && row.about.state === "off" ? strings.t("govern.state.off")
            : row.about && row.about.state === "waiting" && row.modelData.running === 0 ? strings.t("agents.guardOff")
            : row.about && row.modelData.instances === 0 ? strings.t("agents.noCallsYet")
            : row.modelData.running === 0 ? strings.t("agents.notRunning")
            : strings.t("agents.split").arg(root.number(row.modelData.working)).arg(root.number(row.modelData.running - row.modelData.working))
          color: alert ? Commons.Color.urgent : root.fg
          opacity: alert ? 1 : 0.55
          font.pixelSize: Style.font.caption
        }
        Repeater {
          model: [row.modelData.running, row.modelData.instances, row.modelData.calls]
          Txt {
            required property int modelData
            required property int index
            x: card.cols[index + 1][0]; y: row.pad; width: card.cols[index + 1][1]
            horizontalAlignment: Text.AlignRight
            text: root.number(modelData)
            color: index === 0 && modelData > 0 ? Commons.Color.accent : root.fg
            font.bold: index === 0
            opacity: modelData > 0 ? 1 : 0.5
          }
        }
        Txt {
          x: card.cols[4][0]; y: row.pad; width: card.cols[4][1]
          elide: Text.ElideRight
          text: Owl.ago(strings, root.number, row.modelData.lastTs, root.now)
        }
        MouseArea {
          id: rowArea
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: root.openHarness(row.modelData.id)
        }
        // Above the row's own click area. An agent that runs Claude Code's or
        // Codex's hooks has nothing of its own to take out.
        Txt {
          id: action
          readonly property bool off: !!row.about && row.about.state === "off"
          visible: !!row.about && !row.about.through
          x: card.tableWidth - width; y: detailCell.y
          text: strings.t(off ? "govern.button" : "govern.stop")
          color: Commons.Color.accent
          opacity: root.guard.busy ? 0.4 : 1
          font.pixelSize: Style.font.caption
          font.underline: actionArea.containsMouse
          MouseArea {
            id: actionArea
            anchors.fill: parent
            anchors.margins: -Style.space(5)
            hoverEnabled: true
            enabled: !root.guard.busy
            cursorShape: Qt.PointingHandCursor
            onClicked: root.guard.run([action.off ? "govern" : "ungovern", row.modelData.id])
          }
        }
      }
    }
  }

  FoundAgents {
    visible: !!root.discover.result || root.discover.error !== "" || root.guard.error !== ""
    Layout.fillWidth: true
    feed: root.discover
    guard: root.guard
    listed: root.governed
    now: root.now
  }
}
