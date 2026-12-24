import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// One harness (Claude Code, Codex or another agent the guard is in): its totals, its instances (the running
// ones, or every one in the window), then its tool calls, live. Picking an
// instance shows more about it and keeps only its calls in the table.
ColumnLayout {
  id: root
  required property var agents        // AgentsFeed
  required property var feed          // LiveFeed set to this harness or instance
  required property var guard         // GuardState
  property string harnessId: "claude" // claude | codex | another agent's catalog id
  property string instanceId: ""      // the picked instance, or "" for all
  signal back()
  signal pick(string id)              // an instance's id, or ""
  signal openAgent(string id)         // an instance of any harness
  signal openGuarded(string eventId)

  property bool runningOnly: true
  property string showFilter: "all"   // all | guarded
  property bool paused: false
  property real now: Date.now()

  readonly property color fg: Commons.Color.foreground
  // How the guard is in it; null until that's known, and for Codex when it isn't installed.
  readonly property var about: guard.agents[harnessId] || null
  readonly property bool base: harnessId === "claude" || harnessId === "codex"   // has a row, governed or not
  readonly property string name: about ? about.name : Owl.agentName(strings, harnessId)
  readonly property var harness: Owl.harness(harnessId, agents.agents)
  readonly property var mine: agents.agents.filter(function(n) { return n.agent === root.harnessId })
  readonly property var instance: instanceId ? agents.find(instanceId) : null
  // The picked one stays listed even when it isn't running.
  readonly property var instances: Owl.grouped(mine.filter(function(n) {
    return !root.runningOnly || n.running || n.id === root.instanceId
  }))
  readonly property var names: {
    var out = {}
    mine.forEach(function(n) { out[n.id] = n.label })
    return out
  }
  // The filter's options, replaced only when they change, so a refresh doesn't
  // disturb the open menu.
  readonly property string optionsText: JSON.stringify([{ value: "", label: strings.t("agents.allInstances") }]
    .concat(instances.map(function(n) { return { value: n.id, label: root.optionText(n) } })
                     .sort(function(a, b) { return a.label < b.label ? -1 : a.label > b.label ? 1 : 0 })))
  readonly property var options: JSON.parse(optionsText)
  readonly property var rows: feed.calls.filter(function(c) { return root.showFilter === "all" || c.guard !== null })

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  Timer { interval: 15000; repeat: true; running: root.visible; onTriggered: root.now = Date.now() }
  onVisibleChanged: if (visible) now = Date.now()
  onHarnessIdChanged: { runningOnly = true; showFilter = "all"; paused = false }
  onInstanceIdChanged: paused = false

  function agentColor(id) { return Owl.agentColor(id, Commons.Color) }
  function number(n) { return Commons.I18n.formatNumber(n) }
  function clock(ts) {
    if (!ts) return "—"
    var d = new Date(ts)
    var time = d.toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), "HH:mm")
    return d.toDateString() === new Date().toDateString() ? time
      : d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd d MMM") + " " + time
  }
  function ago(ts) { return Owl.ago(strings, root.number, ts, root.now) }
  function status(n) {
    return n.active ? strings.t("swarm.status.working") : n.running ? strings.t("swarm.status.idle")
      : n.kind === "session" ? strings.t("agents.status.closed") : strings.t("swarm.status.finished")
  }
  // Tells apart instances that share a folder name.
  function optionText(n) { return n.label + (n.detail ? " · " + n.detail.slice(0, 40) : n.kind === "session" ? " · " + clock(n.firstTs) : "") }

  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }
  component Note: Txt {
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    wrapMode: Text.Wrap
    opacity: 0.6
    font.pixelSize: Style.font.bodySmall
  }
  // A small labelled value about the harness or an instance.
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

  // ---- the harness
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
        color: root.agentColor(root.harnessId)
      }
      Txt {
        Layout.fillWidth: true
        Layout.preferredWidth: 0
        elide: Text.ElideRight
        text: root.name
        font.pixelSize: Style.font.display
        font.bold: true
      }
      Txt {
        text: root.harness.running ? strings.t("agents.nRunning").arg(root.number(root.harness.running)) : strings.t("agents.notRunning")
        color: root.harness.running ? Commons.Color.accent : root.fg
        opacity: root.harness.running ? 1 : 0.6
        font.bold: root.harness.running > 0
      }
    }
    GridLayout {
      Layout.fillWidth: true
      columns: 5
      columnSpacing: Style.space(16)
      Fact { label: strings.t("agents.col.last"); value: root.ago(root.harness.lastTs) }
      Fact { label: strings.t("agents.working"); value: root.number(root.harness.working) }
      Fact { label: strings.t("agents.sessions"); value: root.number(root.harness.instances) }
      Fact { label: strings.t("agents.subagents"); value: root.number(root.harness.subagents) }
      Fact { label: strings.t("agents.col.calls"); value: root.number(root.harness.calls) }
    }
  }

  // ---- how the guard is in it
  Card {
    visible: !!root.about
    Layout.fillWidth: true
    implicitWidth: 0
    spacing: Style.space(6)
    Note { text: root.about ? strings.t(root.base && root.about.state === "off" ? "govern.about.released" : "govern.about." + root.about.state) : ""; opacity: 0.85 }
    Note { visible: text !== "" && (root.about.state === "unfinished" || root.harness.calls === 0); text: root.about && root.about.step && ["broken", "off"].indexOf(root.about.state) === -1 ? strings.t("govern.step").arg(root.about.step) : "" }
    Note { visible: !!root.about && !root.about.canAsk; text: strings.t("govern.cantAsk") }
    Note { visible: text !== ""; text: root.about ? root.about.note : "" }
    Note { visible: text !== ""; text: root.guard.error === "output" ? strings.t("govern.failed") : root.guard.error; color: Commons.Color.urgent; opacity: 1 }
    RowLayout {
      visible: !!root.about && !root.about.through
      spacing: Style.space(8)
      Button {
        visible: !!root.about && ["broken", "off"].indexOf(root.about.state) !== -1
        text: strings.t(root.about && root.about.state === "off" ? "govern.button" : "govern.again")
        bordered: true
        enabled: !root.guard.busy
        onClicked: root.guard.run(["govern", root.harnessId])
      }
      Button {
        visible: !!root.about && root.about.state !== "off"
        text: strings.t("govern.stop")
        bordered: true
        enabled: !root.guard.busy
        onClicked: { root.guard.run(["ungovern", root.harnessId]); if (!root.base) root.back() }
      }
    }
  }

  // ---- its instances
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Txt { Layout.fillWidth: true; text: strings.t("agents.instances"); font.pixelSize: Style.font.title; font.bold: true }
    Segmented {
      options: [{ value: "running", label: strings.t("agents.col.running") },
                { value: "24", label: strings.t("activity.24h") }, { value: "168", label: strings.t("activity.7d") }]
      value: root.runningOnly ? "running" : String(root.agents.hours)
      onPicked: function(value) {
        root.runningOnly = value === "running"
        if (value !== "running") root.agents.hours = Number(value)
      }
    }
  }
  Card {
    id: card
    Layout.fillWidth: true
    implicitWidth: 0
    spacing: 0

    readonly property real tableWidth: Math.max(0, width - padding * 2)
    readonly property real gap: Style.space(12)
    TextMetrics { id: callsWidth; font.family: Style.font.family; font.pixelSize: Style.font.caption; font.bold: true; font.letterSpacing: 0.5; text: "TOOL CALLS " }
    TextMetrics { id: statusWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "Finished" }
    TextMetrics { id: agoWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "23 hours ago" }
    // [x, width] of instance, tool calls, status, last action.
    readonly property var cols: {
      var t = tableWidth, g = gap
      var fixed = [0, Math.min(callsWidth.advanceWidth + 6, t * 0.16), Math.min(statusWidth.advanceWidth + 4, t * 0.16),
                   Math.min(agoWidth.advanceWidth + 8, t * 0.22)]
      fixed[0] = Math.max(0, t - fixed.reduce(function(a, b) { return a + b }, 0) - g * 3)
      var out = [], x = 0
      for (var i = 0; i < fixed.length; i++) { out.push([x, fixed[i]]); x += fixed[i] + g }
      return out
    }

    Item {
      Layout.fillWidth: true
      Layout.bottomMargin: Style.space(8)
      implicitWidth: 0
      implicitHeight: headName.implicitHeight
      Head { id: headName; x: card.cols[0][0]; width: card.cols[0][1]; text: strings.t("agents.col.instance") }
      Head { x: card.cols[1][0]; width: card.cols[1][1]; text: strings.t("agents.col.calls"); horizontalAlignment: Text.AlignRight }
      Head { x: card.cols[2][0]; width: card.cols[2][1]; text: strings.t("agents.col.status") }
      Head { x: card.cols[3][0]; width: card.cols[3][1]; text: strings.t("agents.col.last") }
    }
    Txt {
      visible: root.instances.length === 0
      Layout.fillWidth: true
      Layout.preferredWidth: 0
      wrapMode: Text.Wrap
      opacity: 0.6
      text: !root.agents.loaded ? "" : root.runningOnly ? strings.t("agents.noneRunning").arg(root.name) : strings.t("agents.none")
    }
    Repeater {
      model: root.instances
      Item {
        id: row
        required property var modelData
        readonly property bool picked: modelData.id === root.instanceId
        readonly property real pad: Style.space(8)
        readonly property real indent: (modelData.depth || 0) * Style.space(14) + Style.space(16)
        Layout.fillWidth: true
        implicitWidth: 0
        implicitHeight: nameCell.implicitHeight + (detailCell.visible ? detailCell.implicitHeight : 0)
          + (facts.visible ? facts.implicitHeight + Style.space(10) : 0) + pad * 2

        Rectangle { anchors.top: parent.top; width: parent.width; height: 1; color: Qt.alpha(root.fg, 0.07) }
        Rectangle {
          anchors.fill: parent
          radius: Style.space(3)
          color: row.picked ? Qt.alpha(Commons.Color.accent, 0.1) : Qt.alpha(root.fg, 0.04)
          visible: row.picked || rowArea.containsMouse
        }
        // Under the facts, so a link in them gets its own clicks.
        MouseArea {
          id: rowArea
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: root.pick(row.picked ? "" : row.modelData.id)
        }

        // A working instance's dot pulses.
        Rectangle {
          x: row.indent - Style.space(16)
          y: row.pad + (nameCell.implicitHeight - height) / 2
          width: Style.space(8); height: Style.space(8); radius: width / 2
          color: root.agentColor(row.modelData.agent)
          opacity: row.modelData.running ? 1 : 0.4
          SequentialAnimation on opacity {
            running: row.modelData.active && root.visible
            loops: Animation.Infinite
            NumberAnimation { to: 0.3; duration: Style.duration(900); easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
          }
        }
        Txt {
          id: nameCell
          x: row.indent; y: row.pad; width: Math.max(0, card.cols[0][1] - row.indent)
          elide: Text.ElideRight
          text: row.modelData.label
          font.pixelSize: Style.font.bodySmall
          font.bold: row.modelData.kind === "session"
        }
        Txt {
          id: detailCell
          visible: text !== ""
          x: row.indent; y: row.pad + nameCell.implicitHeight; width: nameCell.width
          elide: Text.ElideRight
          text: row.modelData.kind === "session" ? row.modelData.detail
            : strings.t("swarm.kind." + row.modelData.kind) + (row.modelData.detail ? " · " + row.modelData.detail : "")
          opacity: 0.55
          font.pixelSize: Style.font.caption
        }
        Txt {
          x: card.cols[1][0]; y: row.pad; width: card.cols[1][1]
          horizontalAlignment: Text.AlignRight
          text: root.number(row.modelData.calls)
          font.pixelSize: Style.font.bodySmall
        }
        Txt {
          x: card.cols[2][0]; y: row.pad; width: card.cols[2][1]
          elide: Text.ElideRight
          text: root.status(row.modelData)
          color: row.modelData.active ? Commons.Color.accent : root.fg
          opacity: row.modelData.active ? 1 : 0.55
          font.pixelSize: Style.font.bodySmall
        }
        Txt {
          x: card.cols[3][0]; y: row.pad; width: card.cols[3][1]
          elide: Text.ElideRight
          text: root.ago(row.modelData.lastTs)
          font.pixelSize: Style.font.bodySmall
        }
        // More about the picked one.
        GridLayout {
          id: facts
          readonly property var parentAgent: row.modelData.parent ? root.agents.find(row.modelData.parent) : null
          visible: row.picked
          x: row.indent
          y: row.pad + nameCell.implicitHeight + (detailCell.visible ? detailCell.implicitHeight : 0) + Style.space(10)
          width: Math.max(0, card.tableWidth - row.indent)
          columns: 4
          columnSpacing: Style.space(16)
          rowSpacing: Style.space(10)
          Fact { visible: row.modelData.project !== ""; Layout.columnSpan: 2; label: strings.t("swarm.project"); value: row.modelData.project }
          Fact { visible: row.modelData.model !== ""; label: strings.t("swarm.model"); value: row.modelData.model }
          Fact { label: strings.t("swarm.started"); value: root.clock(row.modelData.firstTs) }
          Fact { label: strings.t("swarm.messages"); value: root.number(row.modelData.messages) }
          Fact {
            visible: !!facts.parentAgent
            Layout.columnSpan: 2
            label: strings.t("agents.startedBy")
            value: facts.parentAgent ? facts.parentAgent.label + " · " + Owl.agentName(strings, facts.parentAgent.agent) : ""
            link: true
            onActivated: root.openAgent(row.modelData.parent)
          }
        }
      }
    }
  }

  // ---- its tool calls, of every instance or the picked one
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Txt { text: strings.t("nav.live"); font.pixelSize: Style.font.title; font.bold: true }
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
    Dropdown {
      Layout.preferredWidth: Math.max(Style.space(150), root.width * 0.24)
      showLabel: false
      options: root.options
      value: root.instanceId
      onChanged: function(value) { if (value !== root.instanceId) root.pick(value) }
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
  }

  CallTable {
    Layout.fillWidth: true
    showAgent: root.instanceId === ""
    names: root.names
    rows: root.rows
    fresh: root.feed.fresh
    emptyText: root.instance && root.instance.kind === "run" ? strings.t("agents.noLog")
      : !root.feed.primed ? "" : root.feed.calls.length === 0 ? strings.t("agents.noCalls") : strings.t("live.noneFiltered")
    onOpenGuarded: function(eventId) { root.openGuarded(eventId) }
  }
}
