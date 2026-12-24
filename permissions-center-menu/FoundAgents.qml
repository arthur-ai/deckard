import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// What the last scan found that isn't in the main table: one row per agent, with
// a button to put the guard in it, which moves it there. A row opens to show what gave the agent away.
// With no agents to list, the Discover agents button stands in the section's place, without the card.
Card {
  id: root
  required property var feed        // DiscoverFeed
  required property var guard       // GuardState
  property var listed: []           // ids that have a row in the main table instead
  property real now: Date.now()
  property string openId: ""

  readonly property color fg: Commons.Color.foreground
  readonly property var result: feed.result
  readonly property var agents: (result ? result.agents : []).filter(function(a) { return root.listed.indexOf(a.id) === -1 })

  readonly property bool listing: agents.length > 0
  readonly property string lookedFor: result ? strings.t("discover.lookedFor").arg(number(result.known)).arg(result.specVersion)
    .arg(Owl.ago(strings, number, result.scannedAt, now)) : ""

  // off, partly, through or none (no way in yet); the rest are in the main table.
  function governState(id) {
    var a = guard.agents[id]
    return !a ? "none" : a.state === "through" && a.partly ? "partly" : a.state
  }

  implicitWidth: 0
  spacing: 0
  padding: listing ? Style.space(14) : 0
  color: listing ? Qt.alpha(tint, tintAlpha) : "transparent"
  border.width: listing ? 1 : 0

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  function number(n) { return Commons.I18n.formatNumber(n) }

  component Small: Txt {
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    wrapMode: Text.Wrap
    opacity: 0.6
    font.pixelSize: Style.font.bodySmall
  }

  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Txt {
      visible: root.listing
      Layout.fillWidth: true
      text: strings.t("discover.title")
      font.pixelSize: Style.font.subtitle
      font.bold: true
    }
    Button {
      text: strings.t(root.feed.scanning ? "discover.scanning" : "discover.button")
      iconText: "󰑐"
      iconSpinning: root.feed.scanning
      tooltipText: strings.t("discover.tooltip")
      bordered: true
      enabled: !root.feed.scanning
      onClicked: root.feed.scan()
    }
    Item { visible: !root.listing; Layout.fillWidth: true }
  }
  Small {
    Layout.topMargin: Style.space(2)
    Layout.bottomMargin: Style.space(8)
    visible: root.listing
    text: root.lookedFor + " " + strings.t("discover.governHint")
  }
  Small {
    visible: root.feed.error !== ""
    Layout.topMargin: root.listing ? 0 : Style.space(8)
    Layout.bottomMargin: root.listing ? Style.space(8) : 0
    text: root.feed.error ? strings.t("discover.error." + root.feed.error) : ""
    color: Commons.Color.urgent
    opacity: 1
  }
  Small {
    visible: root.guard.error !== ""
    Layout.topMargin: root.listing ? 0 : Style.space(8)
    Layout.bottomMargin: root.listing ? Style.space(8) : 0
    text: root.guard.error === "output" ? strings.t("govern.failed") : root.guard.error
    color: Commons.Color.urgent
    opacity: 1
  }
  Small {
    visible: !!root.result && !root.listing
    Layout.topMargin: Style.space(8)
    text: strings.t(root.result && root.result.gaps.length ? "discover.noneSoFar" : "discover.none") + " " + root.lookedFor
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
            text: strings.t(item.modelData.running ? "discover.running" : item.modelData.traceOnly ? "discover.traceOnly" : "discover.installed")
          }
          Item {
            Layout.alignment: Qt.AlignVCenter
            implicitWidth: Style.space(170)
            implicitHeight: Math.max(governText.implicitHeight, governButton.implicitHeight)
            Txt {
              id: governText
              visible: !governButton.visible
              anchors.verticalCenter: parent.verticalCenter
              width: parent.width
              horizontalAlignment: Text.AlignRight
              elide: Text.ElideRight
              font.pixelSize: Style.font.bodySmall
              color: item.govern === "through" ? Commons.Color.accent : root.fg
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
          visible: item.govern === "off" && !item.about.through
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
        Small { text: item.govern === "none" ? strings.t("govern.none") : item.govern === "off" && item.about.through ? strings.t("govern.about.throughOff").arg(Owl.agentName(strings, item.about.through)) : strings.t("govern.about." + item.govern); opacity: 0.85 }
        Small { visible: !!item.about && item.govern !== "none" && !item.about.canAsk; text: strings.t("govern.cantAsk") }
        Small { visible: !!item.about && item.about.step !== "" && item.govern === "off"; text: item.about ? strings.t("govern.step").arg(item.about.step) : "" }
        Small { visible: !!item.about && item.about.note !== ""; text: item.about ? item.about.note : "" }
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
