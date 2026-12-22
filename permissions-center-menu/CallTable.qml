import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The table of tool calls on the Tool calls page and on a harness's page:
// time, agent, tool, what, project and outcome, newest first. New rows flash
// in; a guarded row opens its detail, any other row expands to show its whole
// command or path.
//
// Laid out by hand rather than with RowLayouts: every column's place comes
// from the card's own width, so a long command can't widen the page and push
// the last columns off the side.
Card {
  id: card
  implicitWidth: 0
  spacing: 0

  property var rows: []               // calls, as LiveFeed gives them
  property var fresh: ({})            // ids to flash once
  property string emptyText: ""
  property bool showAgent: true       // off when they're all one instance's
  property var names: null            // {agentId: name}: name each call's instance, not its harness
  // Instances are named after their project, so naming them drops that column.
  readonly property bool showProject: !(showAgent && names)
  signal openGuarded(string eventId)

  property var expanded: ({})
  readonly property color fg: Commons.Color.foreground

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // "mcp__ccd_turn__update_plan" reads as "update_plan".
  function toolText(name) {
    if (name.indexOf("mcp__") !== 0) return name
    var parts = name.split("__")
    return parts[parts.length - 1] || name
  }
  // The project's own folder name; an expanded row shows the whole path.
  function projectText(path) {
    var parts = path.replace(/\/+$/, "").split("/")
    return parts[parts.length - 1] || path
  }
  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function timeText(ts) {
    var d = new Date(ts)
    var time = d.toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), "HH:mm:ss")
    return d.toDateString() === new Date().toDateString() ? time
      : d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd") + " " + time
  }
  function toggle(id) {
    var e = Object.assign({}, card.expanded)
    if (e[id]) delete e[id]; else e[id] = true
    card.expanded = e
  }

  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }

  readonly property real tableWidth: Math.max(0, width - padding * 2)
  readonly property real gap: Style.space(12)
  // Rows from before today also name the day, which takes a wider column.
  readonly property bool hasOlder: rows.length > 0 && new Date(rows[rows.length - 1].ts).toDateString() !== new Date().toDateString()
  // [x, width] of time, agent, tool, what, project, outcome.
  TextMetrics { id: timeWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: card.hasOlder ? "Mon 00:00:00" : "00:00:00" }
  TextMetrics { id: agentWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "Claude" }
  TextMetrics { id: outcomeWidth; font.family: Style.font.family; font.pixelSize: Style.font.bodySmall; text: "No answer" }
  readonly property var cols: {
    var t = tableWidth, g = gap
    // Time, agent and outcome fit their text; tool and project get a share;
    // what gets the rest, but never less than a quarter of the table.
    var time = Math.min(timeWidth.advanceWidth + 2, t * 0.22)
    // With no agent column, its width and gap go to the others.
    var agent = !card.showAgent ? -g : card.names ? t * 0.17
      : Math.min(agentWidth.advanceWidth + Style.space(13) + 2, t * 0.12)
    var outcome = Math.min(outcomeWidth.advanceWidth + 2, t * 0.12)
    var fixed = [time, agent, t * 0.11, 0, card.showProject ? t * 0.11 : -g, outcome]
    var what = Math.max(0, t - fixed.reduce(function(a, b) { return a + b }, 0) - g * 5)
    fixed[3] = what
    var out = [], x = 0
    for (var i = 0; i < fixed.length; i++) { out.push([x, fixed[i]]); x += fixed[i] + g }
    return out
  }

  Item {
    Layout.fillWidth: true
    Layout.bottomMargin: Style.space(8)
    implicitWidth: 0
    implicitHeight: headTime.implicitHeight
    Head { id: headTime; x: card.cols[0][0]; width: card.cols[0][1]; text: strings.t("col.time") }
    Head { visible: card.showAgent; x: card.cols[1][0]; width: Math.max(0, card.cols[1][1]); text: card.names ? strings.t("agents.col.instance") : strings.t("col.agent") }
    Head { x: card.cols[2][0]; width: card.cols[2][1]; text: strings.t("live.col.tool") }
    Head { x: card.cols[3][0]; width: card.cols[3][1]; text: strings.t("live.col.what") }
    Head { visible: card.showProject; x: card.cols[4][0]; width: Math.max(0, card.cols[4][1]); text: strings.t("live.col.project") }
    Head { x: card.cols[5][0]; width: card.cols[5][1]; text: strings.t("col.outcome") }
  }
  Txt {
    visible: card.rows.length === 0
    Layout.topMargin: Style.space(8)
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    wrapMode: Text.Wrap
    opacity: 0.6
    text: card.emptyText
  }
  Repeater {
    model: card.rows
    Item {
      id: row
      required property var modelData
      readonly property bool open: card.expanded[modelData.id] === true
      readonly property bool isFresh: card.fresh[modelData.id] === true
      readonly property real pad: Style.space(7)
      Layout.fillWidth: true
      implicitWidth: 0
      implicitHeight: Math.max(timeCell.implicitHeight, whatCell.implicitHeight, card.showProject ? projectCell.implicitHeight : 0,
                               outcomeCell.implicitHeight) + pad * 2

      Rectangle { anchors.top: parent.top; width: parent.width; height: 1; color: Qt.alpha(card.fg, 0.07) }
      // A new row flashes in the accent colour and fades.
      Rectangle {
        anchors.fill: parent
        radius: Style.space(3)
        color: row.modelData.guard && row.modelData.guard.outcome === "block" ? Commons.Color.urgent : Commons.Color.accent
        opacity: 0
        Component.onCompleted: if (row.isFresh) flash.start()
        NumberAnimation on opacity { id: flash; running: false; from: 0.22; to: 0; duration: Style.duration(1600); easing.type: Easing.OutCubic }
      }
      Rectangle { anchors.fill: parent; radius: Style.space(3); color: Qt.alpha(card.fg, 0.04); visible: rowArea.containsMouse }

      Txt {
        id: timeCell
        x: card.cols[0][0]; y: row.pad; width: card.cols[0][1]
        elide: Text.ElideRight
        text: card.timeText(row.modelData.ts)
        opacity: 0.7
        font.pixelSize: Style.font.bodySmall
      }
      Rectangle {
        visible: card.showAgent
        x: card.cols[1][0]
        y: row.pad + (timeCell.implicitHeight - height) / 2
        width: Style.space(7); height: Style.space(7); radius: Style.space(2)
        color: card.agentColor(row.modelData.agent)
      }
      Txt {
        visible: card.showAgent
        x: card.cols[1][0] + Style.space(13); y: row.pad; width: Math.max(0, card.cols[1][1] - Style.space(13))
        elide: Text.ElideRight
        text: card.names ? (card.names[row.modelData.agentId] || card.projectText(row.modelData.project))
          : row.modelData.agent === "claude" ? "Claude" : Owl.agentName(strings, row.modelData.agent)
        font.pixelSize: Style.font.bodySmall
      }
      Txt {
        x: card.cols[2][0]; y: row.pad; width: card.cols[2][1]
        elide: Text.ElideRight
        text: card.toolText(row.modelData.tool)
        font.pixelSize: Style.font.bodySmall
        font.bold: true
      }
      Txt {
        id: whatCell
        x: card.cols[3][0]; y: row.pad; width: card.cols[3][1]
        text: row.modelData.text
        elide: row.open ? Text.ElideNone : Text.ElideRight
        wrapMode: row.open ? Text.WrapAnywhere : Text.NoWrap
        maximumLineCount: row.open ? 20 : 1
        font.pixelSize: Style.font.bodySmall
        opacity: 0.85
      }
      Txt {
        id: projectCell
        visible: card.showProject
        x: card.cols[4][0]; y: row.pad; width: Math.max(0, card.cols[4][1])
        elide: Text.ElideRight
        text: row.open ? row.modelData.project : card.projectText(row.modelData.project)
        wrapMode: row.open ? Text.WrapAnywhere : Text.NoWrap
        opacity: 0.55
        font.pixelSize: Style.font.bodySmall
      }
      Item {
        id: outcomeCell
        x: card.cols[5][0]; y: row.pad; width: card.cols[5][1]
        implicitHeight: row.modelData.guard ? statusChip.implicitHeight : statusText.implicitHeight
        height: implicitHeight
        clip: true
        Chip {
          id: statusChip
          visible: !!row.modelData.guard
          kind: row.modelData.guard ? row.modelData.guard.outcome : "block"
          label: row.modelData.guard ? Owl.actionLabel(strings, row.modelData.guard.outcome) : ""
        }
        Txt {
          id: statusText
          visible: !row.modelData.guard
          width: parent.width
          elide: Text.ElideRight
          text: strings.t("live.status." + row.modelData.status)
          color: row.modelData.status === "failed" ? Commons.Color.urgent
            : row.modelData.status === "running" ? Commons.Color.accent : card.fg
          opacity: row.modelData.status === "done" || row.modelData.status === "unknown" ? 0.5 : 1
          font.pixelSize: Style.font.bodySmall
        }
      }
      MouseArea {
        id: rowArea
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: {
          if (row.modelData.guard && row.modelData.guard.event) card.openGuarded(row.modelData.guard.event)
          else card.toggle(row.modelData.id)
        }
      }
    }
  }
}
