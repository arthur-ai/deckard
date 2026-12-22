import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// What the last scan found: one row per agent, with whether the guard is in it
// and a button to put it there. A row opens to show what gave the agent away.
Card {
  id: root
  required property var feed        // DiscoverFeed
  required property var guard       // GuardState
  property real now: Date.now()
  property string openId: ""

  readonly property color fg: Commons.Color.foreground
  readonly property var result: feed.result
  // The agents the guard was put in that the scan didn't list, so they can be let go.
  readonly property var unseen: {
    var found = (result ? result.agents : []).map(function(a) { return a.id }), out = []
    for (var id in guard.agents) {
      var a = guard.agents[id]
      if (["on", "waiting", "unfinished", "broken"].indexOf(a.state) !== -1 && !a.through && found.indexOf(id) === -1)
        out.push({ id: id, name: String(a.name).slice(0, 80), type: "", version: "", running: false, traceOnly: false,
                   isNew: false, unseen: true, evidence: [] })
    }
    return out
  }
  readonly property bool governedAny: unseen.length > 0
  readonly property var agents: (result ? result.agents : []).concat(unseen)

  // on | off | waiting | unfinished | broken | through | partly, or none: no way in yet.
  function governState(id) {
    var a = guard.agents[id]
    return !a ? "none" : a.state === "through" && a.partly ? "partly" : a.state
  }

  implicitWidth: 0
  spacing: 0

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  function number(n) { return Commons.I18n.formatNumber(n) }

  component Small: Txt {
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    wrapMode: Text.Wrap
    opacity: 0.6
    font.pixelSize: Style.font.bodySmall
  }

  Txt { text: strings.t("discover.title"); font.pixelSize: Style.font.subtitle; font.bold: true }
  Small {
    Layout.topMargin: Style.space(2)
    Layout.bottomMargin: Style.space(8)
    visible: !!root.result
    text: root.result ? strings.t("discover.subtitle").arg(root.number(root.result.known)).arg(root.result.specVersion)
      .arg(Owl.ago(strings, root.number, root.result.scannedAt, root.now)) : ""
  }
  Small {
    visible: root.feed.error !== ""
    Layout.bottomMargin: Style.space(8)
    text: root.feed.error ? strings.t("discover.error." + root.feed.error) : ""
    color: Commons.Color.urgent
    opacity: 1
  }
  Small {
    visible: root.guard.error !== ""
    Layout.bottomMargin: Style.space(8)
    text: root.guard.error === "output" ? strings.t("govern.failed") : root.guard.error
    color: Commons.Color.urgent
    opacity: 1
  }
  Small {
    visible: !!root.result && root.agents.length === 0
    text: strings.t(root.result && root.result.gaps.length ? "discover.noneSoFar" : "discover.none")
  }

  Repeater {
    model: root.agents
    ColumnLayout {
      id: item
      required property var modelData
      readonly property bool open: root.openId === modelData.id
      readonly property string govern: root.governState(modelData.id)
      readonly property var about: root.guard.agents[modelData.id] || null
      Layout.fillWidth: true
      spacing: 0

      Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(root.fg, 0.07) }
      Item {
        Layout.fillWidth: true
        implicitHeight: line.implicitHeight + Style.space(16)
        Rectangle { anchors.fill: parent; radius: Style.space(3); color: Qt.alpha(root.fg, 0.04); visible: area.containsMouse }
        RowLayout {
          id: line
          anchors.left: parent.left; anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(10)
          Rectangle {
            implicitWidth: Style.space(8); implicitHeight: width; radius: width / 2
            color: item.modelData.running ? Commons.Color.accent : root.fg
            opacity: item.modelData.running ? 1 : 0.3
          }
          ColumnLayout {
            Layout.fillWidth: true
            Layout.preferredWidth: 0
            spacing: 0
            Txt { Layout.fillWidth: true; Layout.preferredWidth: 0; elide: Text.ElideRight; font.bold: true; text: item.modelData.name }
            Txt {
              Layout.fillWidth: true; Layout.preferredWidth: 0
              elide: Text.ElideRight
              opacity: 0.55
              font.pixelSize: Style.font.caption
              text: item.modelData.version ? strings.t("discover.typeVersion").arg(item.modelData.type).arg(item.modelData.version) : item.modelData.type
            }
          }
          Chip { visible: item.modelData.isNew; Layout.alignment: Qt.AlignVCenter; kind: "add"; label: strings.t("discover.new") }
          Txt {
            font.pixelSize: Style.font.bodySmall
            color: item.modelData.running ? Commons.Color.accent : root.fg
            opacity: item.modelData.running ? 1 : 0.6
            text: strings.t(item.modelData.unseen ? "discover.unseen" : item.modelData.running ? "discover.running" : item.modelData.traceOnly ? "discover.traceOnly" : "discover.installed")
          }
          Item {
            Layout.alignment: Qt.AlignVCenter
            implicitWidth: Style.space(170)
            implicitHeight: Math.max(governText.implicitHeight, governButton.implicitHeight)
            Txt {
              id: governText
              visible: item.govern !== "off"
              anchors.verticalCenter: parent.verticalCenter
              width: parent.width
              horizontalAlignment: Text.AlignRight
              elide: Text.ElideRight
              font.pixelSize: Style.font.bodySmall
              font.bold: item.govern === "on"
              color: ["broken", "unfinished"].indexOf(item.govern) !== -1 ? Commons.Color.urgent : ["on", "through"].indexOf(item.govern) !== -1 ? Commons.Color.accent : root.fg
              opacity: item.govern === "none" ? 0.45 : 1
              text: strings.t("govern.state." + item.govern)
            }
          }
        }
        MouseArea {
          id: area
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onClicked: root.openId = item.open ? "" : item.modelData.id
        }
        // Over the row's own click area, in the space the row keeps for it.
        Button {
          id: governButton
          visible: item.govern === "off"
          anchors.right: parent.right; anchors.verticalCenter: parent.verticalCenter
          text: strings.t("govern.button")
          tooltipText: strings.t("govern.tooltip")
          bordered: true
          enabled: !root.guard.busy
          onClicked: root.guard.run(["govern", item.modelData.id])
        }
      }
      ColumnLayout {
        visible: item.open
        Layout.fillWidth: true
        Layout.leftMargin: Style.space(18)
        Layout.bottomMargin: Style.space(10)
        spacing: Style.space(4)
        Small { text: item.govern === "none" ? strings.t("govern.none") : strings.t("govern.about." + item.govern); opacity: 0.85 }
        Small { visible: !!item.about && item.govern !== "none" && !item.about.canAsk; text: strings.t("govern.cantAsk") }
        Small { visible: !!item.about && item.about.step !== "" && ["on", "off", "waiting", "unfinished"].indexOf(item.govern) !== -1; text: item.about ? strings.t("govern.step").arg(item.about.step) : "" }
        Small { visible: !!item.about && item.about.note !== ""; text: item.about ? item.about.note : "" }
        Button {
          visible: ["on", "waiting", "unfinished", "broken"].indexOf(item.govern) !== -1 && !(item.about && item.about.through)
          text: strings.t(item.govern === "broken" ? "govern.again" : "govern.stop")
          bordered: true
          enabled: !root.guard.busy
          onClicked: root.guard.run([item.govern === "broken" ? "govern" : "ungovern", item.modelData.id])
        }
        Small { visible: item.modelData.traceOnly; text: strings.t("discover.traceHint") }
        Repeater {
          model: item.open ? item.modelData.evidence : []
          Small {
            required property var modelData
            wrapMode: Text.WrapAnywhere
            text: strings.t("discover.evidence").arg(strings.t("discover.route." + modelData.route))
              .arg(modelData.path && modelData.path.charAt(0) === "/" ? modelData.path : modelData.id)
          }
        }
      }
    }
  }

  Small {
    visible: !!root.result && root.result.gaps.length > 0
    Layout.topMargin: Style.space(8)
    text: root.result ? strings.t("discover.gaps").arg(root.result.gaps.map(function(g) {
      var key = "discover.source." + g.source, name = strings.t(key)
      return name === key ? g.source : name      // a source a newer spec added
    }).filter(function(name, i, all) { return all.indexOf(name) === i }).join(", ")) : ""
  }
}
