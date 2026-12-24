import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The swarm: every open session, and the agents they started that are still
// going, as nodes, and a line
// between two agents that talked: a session starting or messaging a subagent,
// the subagent reporting back, one agent running another. Each new message
// sends a dot along its line, from the sender to the receiver. Sessions that
// talked to nobody sit in a row at the bottom. Click an agent for its details
// and messages in the panel on the right.
ColumnLayout {
  id: root
  required property var feed          // SwarmFeed
  property real viewHeight: 800
  signal openAgent(string id)

  property string selected: ""
  property var nodeIds: []            // replaced only when the set of agents changes
  property var nodeMap: ({})
  property var layout: ({ pos: {}, soloTop: -1 })
  property var pulses: []             // [{ from, to, sender, start }]
  property var seenEvents: ({})
  property bool primed: false
  property real now: Date.now()

  readonly property color fg: Commons.Color.foreground
  readonly property int pulseDuration: Style.duration(1400) || 1
  readonly property var chosen: root.nodeMap[root.selected] || null

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function clock(ts) {
    var d = new Date(ts)
    var time = d.toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), "HH:mm:ss")
    return d.toDateString() === new Date().toDateString() ? time
      : d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd") + " " + time
  }
  function ago(ts) {
    var minutes = Math.floor((root.now - ts) / 60000)
    if (minutes < 1) return strings.t("swarm.ago.now")
    if (minutes < 60) return strings.tn("swarm.ago.min", minutes).arg(Commons.I18n.formatNumber(minutes))
    var hours = Math.floor(minutes / 60)
    return strings.tn("swarm.ago.hour", hours).arg(Commons.I18n.formatNumber(hours))
  }
  function kindText(n) {
    return Owl.agentName(strings, n.agent) + " · " + strings.t("swarm.kind." + n.kind)
  }
  function statusText(n) {
    return n.active ? strings.t("swarm.status.working") : n.finished ? strings.t("swarm.status.finished") : strings.t("swarm.status.idle")
  }

  // ---- layout
  //
  // Agents that talked form trees (a session, its subagents, theirs, and runs
  // of the other agent), each laid out radially in a cell of a grid. Sessions
  // that talked to nobody go in rows along the bottom.
  function computeLayout(nodes, w, h) {
    var pos = {}
    if (w <= 0 || h <= 0 || nodes.length === 0) return { pos: pos, soloTop: -1 }
    var children = {}, roots = []
    nodes.forEach(function(n) {
      if (n.parent) (children[n.parent] = children[n.parent] || []).push(n)
      else roots.push(n)
    })
    Object.keys(children).forEach(function(k) { children[k].sort(function(a, b) { return a.firstTs - b.firstTs }) })
    var trees = roots.filter(function(n) { return children[n.id] }).sort(function(a, b) { return a.firstTs - b.firstTs })
    var solos = roots.filter(function(n) { return !children[n.id] }).sort(function(a, b) { return b.lastTs - a.lastTs })

    // Solo sessions: rows at the bottom, as many per row as fit.
    var soloGap = Style.space(120)
    var perRow = Math.max(1, Math.floor((w - Style.space(40)) / soloGap))
    var soloRows = trees.length === 0 ? Math.ceil(solos.length / perRow) : Math.min(3, Math.ceil(solos.length / perRow))
    var rowH = Style.space(86)
    var soloTop = trees.length === 0 ? Math.max(0, (h - soloRows * rowH) / 2) : h - soloRows * rowH
    solos.forEach(function(n, i) {
      var row = Math.floor(i / perRow), col = i % perRow
      if (row >= soloRows) return
      var inRow = Math.min(perRow, solos.length - row * perRow)
      var x0 = (w - (inRow - 1) * soloGap) / 2
      pos[n.id] = { x: x0 + col * soloGap, y: soloTop + row * rowH + rowH * 0.4 }
    })

    // Trees: a grid of cells over the rest.
    var top = trees.length && solos.length ? soloTop - Style.space(10) : h
    if (trees.length) {
      var cols = Math.max(1, Math.round(Math.sqrt(trees.length * w / Math.max(1, top))))
      cols = Math.min(cols, trees.length)
      var rows = Math.ceil(trees.length / cols)
      var cw = w / cols, ch = top / rows
      function weight(n) {
        var kids = children[n.id] || []
        return kids.length ? kids.reduce(function(s, k) { return s + weight(k) }, 0) : 1
      }
      function depth(n) {
        var kids = children[n.id] || []
        return 1 + (kids.length ? Math.max.apply(null, kids.map(depth)) : 0)
      }
      trees.forEach(function(t, i) {
        var cx = cw * (i % cols + 0.5), cy = ch * (Math.floor(i / cols) + 0.5)
        var radius = Math.max(Style.space(40), Math.min(cw, ch) / 2 - Style.space(46))
        var levels = depth(t) - 1
        pos[t.id] = { x: cx, y: cy }
        function place(n, from, to, level) {
          var kids = children[n.id] || []
          var total = kids.reduce(function(s, k) { return s + weight(k) }, 0)
          var a = from
          kids.forEach(function(k) {
            var span = (to - from) * weight(k) / total
            var mid = a + span / 2
            var r = radius * level / levels
            pos[k.id] = { x: cx + Math.cos(mid) * r, y: cy + Math.sin(mid) * r * 0.82 }
            place(k, a, a + span, level + 1)
            a += span
          })
        }
        // One child hangs below its parent; more fan out all around.
        var kids = children[t.id]
        if (kids.length === 1 && levels === 1) place(t, Math.PI / 2 - 0.01, Math.PI / 2 + 0.01, 1)
        else place(t, -Math.PI / 2, Math.PI * 1.5, 1)
      })
    }
    return { pos: pos, soloTop: solos.length && trees.length ? soloTop : -1 }
  }

  function rebuild() {
    var map = {}, ids = []
    root.feed.nodes.forEach(function(n) { map[n.id] = n; ids.push(n.id) })
    root.nodeMap = map
    if (ids.join("\n") !== root.nodeIds.join("\n")) root.nodeIds = ids
    root.layout = computeLayout(root.feed.nodes, stage.width, stage.height)
    if (root.feed.loaded && root.selected && !map[root.selected]) root.selected = ""
    lines.requestPaint()
  }

  // New messages each send a dot along their line. Nothing moves on the
  // first load; a burst of messages is staggered so each dot shows.
  function noteMessages() {
    var seen = root.seenEvents, fresh = [], clock = Date.now()
    root.feed.edges.forEach(function(e) {
      e.events.forEach(function(v) {
        var key = e.from + "|" + e.to + "|" + v.ts + "|" + v.dir
        if (seen[key]) return
        seen[key] = true
        if (!root.primed) return
        var sender = v.dir === "out" ? e.from : e.to
        var receiver = v.dir === "out" ? e.to : e.from
        fresh.push({ from: sender, to: receiver, edgeFrom: e.from, edgeTo: e.to, sender: sender })
      })
    })
    root.seenEvents = seen
    root.primed = root.feed.loaded
    if (!fresh.length) return
    var pulses = root.pulses.filter(function(p) { return clock - p.start < root.pulseDuration })
    fresh.slice(-20).forEach(function(p, i) { p.start = clock + i * 250; pulses.push(p) })
    root.pulses = pulses
  }

  Connections {
    target: root.feed
    function onNodesChanged() { root.rebuild() }
    function onEdgesChanged() { root.noteMessages(); lines.requestPaint() }
  }
  Component.onCompleted: rebuild()

  // Moves the dots while there are any; otherwise only redraws now and then
  // so lines dim as their last message ages.
  Timer {
    interval: root.pulses.length ? 16 : 5000
    repeat: true
    running: root.visible
    onTriggered: {
      root.now = Date.now()
      if (root.pulses.length) {
        var live = root.pulses.filter(function(p) { return root.now - p.start < root.pulseDuration })
        if (live.length !== root.pulses.length) root.pulses = live
      }
      lines.requestPaint()
    }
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
        Txt { text: strings.t("swarm.title"); font.pixelSize: Style.font.display; font.bold: true }
        RowLayout {
          spacing: Style.space(5)
          Rectangle {
            implicitWidth: Style.space(8)
            implicitHeight: Style.space(8)
            radius: width / 2
            color: Commons.Color.accent
            SequentialAnimation on opacity {
              running: root.feed.active
              loops: Animation.Infinite
              NumberAnimation { to: 0.35; duration: Style.duration(900); easing.type: Easing.InOutSine }
              NumberAnimation { to: 1; duration: Style.duration(900); easing.type: Easing.InOutSine }
            }
          }
          Txt { text: strings.t("live.live"); color: Commons.Color.accent; font.pixelSize: Style.font.bodySmall; font.bold: true }
        }
      }
      Txt {
        Layout.fillWidth: true
        Layout.preferredWidth: 0
        wrapMode: Text.Wrap
        opacity: 0.6
        font.pixelSize: Style.font.bodySmall
        text: root.feed.failed && !root.feed.loaded ? strings.t("error") : strings.t("swarm.subtitle")
      }
    }
    Segmented {
      Layout.alignment: Qt.AlignTop
      options: [{ value: "15", label: strings.t("swarm.15m") }, { value: "60", label: strings.t("swarm.1h") },
                { value: "360", label: strings.t("swarm.6h") }, { value: "1440", label: strings.t("swarm.24h") }]
      value: String(root.feed.minutes)
      onPicked: function(value) { root.feed.minutes = Number(value) }
    }
  }

  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(16)

    // ---- the graph
    Card {
      Layout.fillWidth: true
      Layout.preferredWidth: 0
      Layout.preferredHeight: Math.max(Style.space(440), root.viewHeight - Style.space(150))
      implicitWidth: 0
      padding: Style.space(8)

      Item {
        id: stage
        Layout.fillWidth: true
        Layout.fillHeight: true
        clip: true
        onWidthChanged: root.rebuild()
        onHeightChanged: root.rebuild()

        MouseArea { anchors.fill: parent; onClicked: root.selected = "" }

        Txt {
          anchors.centerIn: parent
          visible: root.feed.loaded && root.nodeIds.length === 0
          opacity: 0.6
          text: strings.t("swarm.none")
        }

        // A faint line over the solo sessions' rows.
        Rectangle {
          visible: root.layout.soloTop > 0
          x: Style.space(20)
          width: parent.width - Style.space(40)
          y: root.layout.soloTop - Style.space(6)
          height: 1
          color: Qt.alpha(root.fg, 0.08)
        }
        Txt {
          visible: root.layout.soloTop > 0
          x: Style.space(20)
          y: root.layout.soloTop
          text: strings.t("swarm.solo")
          opacity: 0.45
          font.pixelSize: Style.font.caption
          font.capitalization: Font.AllUppercase
          font.letterSpacing: 0.5
        }

        // Lines and moving dots.
        Canvas {
          id: lines
          anchors.fill: parent
          renderStrategy: Canvas.Cooperative

          function curve(a, b) {
            // A gentle arc: the control point sits off the middle, to one side.
            var mx = (a.x + b.x) / 2, my = (a.y + b.y) / 2
            var dx = b.x - a.x, dy = b.y - a.y
            return { x: mx - dy * 0.18, y: my + dx * 0.18 }
          }
          function at(a, c, b, t) {
            var u = 1 - t
            return { x: u * u * a.x + 2 * u * t * c.x + t * t * b.x, y: u * u * a.y + 2 * u * t * c.y + t * t * b.y }
          }

          onPaint: {
            var ctx = getContext("2d")
            ctx.reset()
            var pos = root.layout.pos, now = root.now
            root.feed.edges.forEach(function(e) {
              var a = pos[e.from], b = pos[e.to]
              if (!a || !b) return
              var last = e.events.length ? e.events[e.events.length - 1].ts : 0
              var recent = now - last < 60000
              var picked = root.selected && (e.from === root.selected || e.to === root.selected)
              var tone = e.kind === "run" ? Commons.Color.warning : root.fg
              ctx.strokeStyle = Qt.alpha(tone, picked ? 0.75 : recent ? 0.55 : 0.2)
              ctx.lineWidth = picked || recent ? 2.5 : 1.5
              var c = curve(a, b)
              ctx.beginPath()
              ctx.moveTo(a.x, a.y)
              ctx.quadraticCurveTo(c.x, c.y, b.x, b.y)
              ctx.stroke()
            })
            root.pulses.forEach(function(p) {
              var t = (now - p.start) / root.pulseDuration
              if (t < 0 || t > 1) return
              var a = pos[p.edgeFrom], b = pos[p.edgeTo]
              if (!a || !b) return
              var c = curve(a, b)
              var eased = 1 - Math.pow(1 - t, 3)
              var point = at(a, c, b, p.from === p.edgeFrom ? eased : 1 - eased)
              var sender = root.nodeMap[p.sender]
              var color = root.agentColor(sender ? sender.agent : "claude")
              var fade = t > 0.85 ? (1 - t) / 0.15 : 1
              ctx.fillStyle = Qt.alpha(color, 0.25 * fade)
              ctx.beginPath(); ctx.arc(point.x, point.y, 9, 0, Math.PI * 2); ctx.fill()
              ctx.fillStyle = Qt.alpha(color, fade)
              ctx.beginPath(); ctx.arc(point.x, point.y, 4, 0, Math.PI * 2); ctx.fill()
            })
          }
        }

        // Agents.
        Repeater {
          model: root.nodeIds
          Item {
            id: agent
            required property string modelData
            readonly property var n: root.nodeMap[modelData] || ({ agent: "other", kind: "session", label: "", active: false })
            readonly property var p: root.layout.pos[modelData] || ({ x: -100, y: -100 })
            readonly property real size: n.kind === "session" ? Style.space(38) : n.kind === "subagent" ? Style.space(28) : Style.space(24)
            readonly property color tone: root.agentColor(n.agent)
            readonly property bool picked: root.selected === modelData
            x: p.x
            y: p.y
            width: 0
            height: 0
            z: picked ? 2 : 1
            Behavior on x { NumberAnimation { duration: Style.duration(260); easing.type: Easing.OutCubic } }
            Behavior on y { NumberAnimation { duration: Style.duration(260); easing.type: Easing.OutCubic } }

            // Working: a ring that keeps spreading out.
            Rectangle {
              anchors.centerIn: parent
              width: agent.size
              height: agent.size
              radius: width / 2
              color: "transparent"
              border.width: 2
              border.color: agent.tone
              visible: agent.n.active
              opacity: 0
              SequentialAnimation on scale {
                running: agent.n.active && root.visible
                loops: Animation.Infinite
                NumberAnimation { from: 1; to: 1.9; duration: Style.duration(1600) || 1; easing.type: Easing.OutCubic }
              }
              SequentialAnimation on opacity {
                running: agent.n.active && root.visible
                loops: Animation.Infinite
                NumberAnimation { from: 0.7; to: 0; duration: Style.duration(1600) || 1; easing.type: Easing.OutCubic }
              }
            }
            Rectangle {
              id: disc
              anchors.centerIn: parent
              width: agent.size
              height: agent.size
              radius: width / 2
              color: Qt.alpha(agent.tone, agent.n.active ? 0.35 : 0.16)
              border.width: agent.picked ? 3 : 2
              border.color: agent.picked ? root.fg : Qt.alpha(agent.tone, agent.n.active ? 1 : 0.6)
              Txt {
                anchors.centerIn: parent
                text: agent.n.kind === "run" ? "󰆍" : agent.n.kind === "subagent" ? "󱙺" : "󰚩"
                color: agent.tone
                opacity: agent.n.active ? 1 : 0.75
                font.pixelSize: agent.size * 0.5
              }
            }
            // A label below, like a map's place names.
            Rectangle {
              anchors.horizontalCenter: parent.horizontalCenter
              y: agent.size / 2 + Style.space(4)
              width: Math.min(labelText.implicitWidth + Style.space(12), Style.space(150))
              height: labelText.implicitHeight + Style.space(4)
              radius: height / 2
              color: Qt.alpha(Commons.Color.background, 0.9)
              border.width: 1
              border.color: Qt.alpha(root.fg, agent.picked ? 0.5 : 0.15)
              Txt {
                id: labelText
                anchors.centerIn: parent
                width: Math.min(implicitWidth, Style.space(138))
                elide: Text.ElideRight
                text: agent.n.label
                font.pixelSize: Style.font.caption
                font.bold: agent.n.kind === "session"
                opacity: agent.n.active || agent.picked ? 1 : 0.8
              }
            }
            MouseArea {
              x: -agent.size / 2
              y: -agent.size / 2
              width: agent.size
              height: agent.size + Style.space(26)
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.selected = agent.picked ? "" : agent.modelData
            }
          }
        }
      }
    }

    // ---- the side panel
    Card {
      Layout.preferredWidth: root.width * 0.34
      Layout.maximumWidth: root.width * 0.34
      Layout.preferredHeight: Math.max(Style.space(440), root.viewHeight - Style.space(150))
      Layout.alignment: Qt.AlignTop
      implicitWidth: 0
      clip: true

      component Section: Txt {
        Layout.topMargin: Style.space(8)
        opacity: 0.55
        font.pixelSize: Style.font.caption
        font.bold: true
        font.capitalization: Font.AllUppercase
        font.letterSpacing: 0.5
      }
      component Line: Txt {
        Layout.fillWidth: true
        Layout.preferredWidth: 0
        wrapMode: Text.Wrap
        font.pixelSize: Style.font.bodySmall
      }

      // Nothing chosen: the swarm as a whole.
      ColumnLayout {
        id: summary
        visible: !root.chosen
        Layout.fillWidth: true
        spacing: Style.space(6)

        readonly property var sessions: root.feed.nodes.filter(function(n) { return n.kind === "session" })
        readonly property var subagents: root.feed.nodes.filter(function(n) { return n.kind === "subagent" })
        readonly property var runs: root.feed.nodes.filter(function(n) { return n.kind === "run" })
        readonly property var working: root.feed.nodes.filter(function(n) { return n.active })
        readonly property int sent: root.feed.edges.reduce(function(s, e) { return s + e.events.filter(function(v) { return v.dir === "out" }).length }, 0)
        readonly property int back: root.feed.edges.reduce(function(s, e) { return s + e.events.filter(function(v) { return v.dir === "back" }).length }, 0)
        readonly property var links: root.feed.edges.slice().sort(function(a, b) { return b.events.length - a.events.length }).slice(0, 5)

        Txt { text: strings.t("swarm.summary"); font.pixelSize: Style.font.title; font.bold: true }
        Line {
          opacity: 0.6
          text: [strings.tn("swarm.sessions", summary.sessions.length).arg(Commons.I18n.formatNumber(summary.sessions.length)),
                 strings.tn("swarm.subagents", summary.subagents.length).arg(Commons.I18n.formatNumber(summary.subagents.length)),
                 strings.tn("swarm.runs", summary.runs.length).arg(Commons.I18n.formatNumber(summary.runs.length))].join(" · ")
        }
        RowLayout {
          Layout.fillWidth: true
          Layout.topMargin: Style.space(6)
          spacing: Style.space(8)
          Repeater {
            model: [{ label: strings.t("swarm.requests"), value: summary.sent, glyph: "󰁝" },
                    { label: strings.t("swarm.replies"), value: summary.back, glyph: "󰁅" }]
            Rectangle {
              required property var modelData
              Layout.fillWidth: true
              Layout.preferredWidth: 0
              implicitHeight: stat.implicitHeight + Style.space(14)
              radius: Style.space(5)
              color: Qt.alpha(Commons.Color.accent, 0.12)
              ColumnLayout {
                id: stat
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(10)
                anchors.rightMargin: Style.space(10)
                spacing: 0
                Txt { text: modelData.glyph + " " + Commons.I18n.formatNumber(modelData.value); font.pixelSize: Style.font.title; font.bold: true }
                Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: modelData.label; opacity: 0.6; font.pixelSize: Style.font.caption }
              }
            }
          }
        }

        Section { text: strings.t("swarm.working") }
        Line { visible: summary.working.length === 0; opacity: 0.6; text: strings.t("swarm.nobodyWorking") }
        Repeater {
          model: summary.working.slice(0, 8)
          Item {
            required property var modelData
            Layout.fillWidth: true
            implicitHeight: workRow.implicitHeight + Style.space(6)
            RowLayout {
              id: workRow
              anchors.left: parent.left
              anchors.right: parent.right
              anchors.verticalCenter: parent.verticalCenter
              spacing: Style.space(8)
              Rectangle { implicitWidth: Style.space(7); implicitHeight: Style.space(7); radius: width / 2; color: root.agentColor(modelData.agent) }
              Txt { Layout.fillWidth: true; Layout.preferredWidth: 0; elide: Text.ElideRight; text: modelData.label; font.pixelSize: Style.font.bodySmall; font.bold: true }
              Txt { text: strings.t("swarm.kind." + modelData.kind); opacity: 0.55; font.pixelSize: Style.font.caption }
            }
            MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.selected = modelData.id }
          }
        }

        Section { text: strings.t("swarm.links") }
        Line { visible: summary.links.length === 0; opacity: 0.6; text: strings.t("swarm.noLinks") }
        Repeater {
          model: summary.links
          ColumnLayout {
            required property var modelData
            readonly property var a: root.nodeMap[modelData.from]
            readonly property var b: root.nodeMap[modelData.to]
            Layout.fillWidth: true
            spacing: 0
            Line { text: (a ? a.label : "") + "  ⇄  " + (b ? b.label : ""); font.bold: true; elide: Text.ElideRight; wrapMode: Text.NoWrap }
            Line { opacity: 0.55; text: strings.tn("swarm.messagesCount", modelData.events.length).arg(Commons.I18n.formatNumber(modelData.events.length)) }
          }
        }

        Section { text: strings.t("swarm.legendTitle") }
        Line { opacity: 0.6; text: strings.t("swarm.legend") }
        RowLayout {
          spacing: Style.space(12)
          Repeater {
            model: [{ agent: "claude", label: "Claude Code" }, { agent: "codex", label: "Codex" }]
            RowLayout {
              required property var modelData
              spacing: Style.space(5)
              Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: width / 2; color: root.agentColor(modelData.agent) }
              Txt { text: modelData.label; font.pixelSize: Style.font.caption }
            }
          }
        }
      }

      // An agent chosen: its details and messages.
      ColumnLayout {
        id: details
        visible: !!root.chosen
        Layout.fillWidth: true
        spacing: Style.space(4)

        readonly property var n: root.chosen || ({ agent: "other", kind: "session", label: "", detail: "", model: "", project: "", firstTs: 0, lastTs: 0, calls: 0 })
        readonly property var messages: {
          var sel = root.selected, out = []
          root.feed.edges.forEach(function(e) {
            if (e.from !== sel && e.to !== sel) return
            var peer = root.nodeMap[e.from === sel ? e.to : e.from]
            e.events.forEach(function(v) {
              var sent = (e.from === sel) === (v.dir === "out")
              out.push({ ts: v.ts, sent: sent, peer: peer ? peer.label : "", agent: peer ? peer.agent : "other", text: v.text })
            })
          })
          return out.sort(function(a, b) { return b.ts - a.ts }).slice(0, 40)
        }

        Txt {
          text: "‹ " + strings.t("swarm.clear")
          color: Commons.Color.accent
          font.pixelSize: Style.font.bodySmall
          MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.selected = "" }
        }
        RowLayout {
          Layout.topMargin: Style.space(6)
          spacing: Style.space(8)
          Rectangle { implicitWidth: Style.space(10); implicitHeight: Style.space(10); radius: width / 2; color: root.agentColor(details.n.agent) }
          Txt { Layout.fillWidth: true; Layout.preferredWidth: 0; elide: Text.ElideRight; text: details.n.label; font.pixelSize: Style.font.title; font.bold: true }
        }
        Line { opacity: 0.6; text: root.kindText(details.n) + " · " + root.statusText(details.n) }
        Line { visible: details.n.detail !== ""; Layout.topMargin: Style.space(4); text: details.n.detail }
        Txt {
          Layout.topMargin: Style.space(6)
          text: strings.t("swarm.openAgent") + " ›"
          color: Commons.Color.accent
          font.pixelSize: Style.font.bodySmall
          MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.openAgent(root.selected) }
        }

        GridLayout {
          Layout.fillWidth: true
          Layout.topMargin: Style.space(8)
          columns: 1
          rowSpacing: Style.space(1)
          Txt { visible: details.n.model !== ""; text: strings.t("swarm.model"); opacity: 0.55; font.pixelSize: Style.font.caption }
          Line { visible: details.n.model !== ""; text: details.n.model }
          Txt { visible: details.n.project !== ""; text: strings.t("swarm.project"); opacity: 0.55; font.pixelSize: Style.font.caption }
          Line { visible: details.n.project !== ""; text: details.n.project; wrapMode: Text.WrapAnywhere }
          Txt { text: strings.t("swarm.started"); opacity: 0.55; font.pixelSize: Style.font.caption }
          Line { text: root.clock(details.n.firstTs) }
          Txt { text: strings.t("swarm.lastActive"); opacity: 0.55; font.pixelSize: Style.font.caption }
          Line { text: root.ago(details.n.lastTs) }
          Txt { text: strings.t("swarm.calls"); opacity: 0.55; font.pixelSize: Style.font.caption }
          Line { text: Commons.I18n.formatNumber(details.n.calls) }
        }

        Section { text: strings.t("swarm.messages") }
        Line { visible: details.messages.length === 0; opacity: 0.6; text: strings.t("swarm.noMessages") }
        Repeater {
          model: details.messages
          ColumnLayout {
            required property var modelData
            Layout.fillWidth: true
            Layout.topMargin: Style.space(4)
            spacing: Style.space(1)
            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(6)
              Txt { text: modelData.sent ? "󰁝" : "󰁅"; color: modelData.sent ? Commons.Color.accent : root.agentColor(modelData.agent); font.pixelSize: Style.font.bodySmall }
              Txt {
                Layout.fillWidth: true
                Layout.preferredWidth: 0
                elide: Text.ElideRight
                text: (modelData.sent ? strings.t("swarm.to") : strings.t("swarm.from")).arg(modelData.peer)
                font.pixelSize: Style.font.bodySmall
                font.bold: true
              }
              Txt { text: root.clock(modelData.ts); opacity: 0.5; font.pixelSize: Style.font.caption }
            }
            Line {
              visible: modelData.text !== ""
              text: modelData.text
              maximumLineCount: 3
              elide: Text.ElideRight
              opacity: 0.75
              font.pixelSize: Style.font.caption
            }
          }
        }
      }

      Item { Layout.fillHeight: true }
    }
  }
}
