import QtQuick
import QtQuick.Effects
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The popup card's content: the last 24 hours at a glance, the newest guarded
// actions, and the way into the window. Shown by BarWidget's PopupCard.
ColumnLayout {
  id: column
  required property var stats
  required property var guardState
  signal openWindow(string page, string eventId)

  readonly property int activeAgents: stats.agents.filter(function(a) { return a.total > 0 }).length
  // The three newest guarded actions of the last 24 hours.
  readonly property var guardedToday: stats.guarded.filter(function(g) { return g.ts > Date.now() - 24 * 3600 * 1000 }).slice(0, 3)
  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }

  spacing: Style.space(10)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }


  // ---- header: what happened, and whether the guard is on
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(10)
    Rectangle {
      implicitWidth: Style.space(34)
      implicitHeight: Style.space(34)
      radius: Style.space(6)
      color: Qt.alpha(Commons.Color.accent, 0.14)
      Image {
        anchors.centerIn: parent
        width: Style.space(20) * 91 / 96
        height: Style.space(20)
        source: Qt.resolvedUrl("owl.svg")
        sourceSize.width: width * 2
        sourceSize.height: height * 2
        layer.enabled: true
        layer.effect: MultiEffect { brightness: 1.0; colorization: 1.0; colorizationColor: Commons.Color.accent }
      }
    }
    ColumnLayout {
      Layout.fillWidth: true
      spacing: 0
      Txt { text: strings.t("popup.title"); color: Commons.Color.popups.text; font.pixelSize: Style.font.subtitle; font.bold: true }
      Txt {
        Layout.fillWidth: true
        elide: Text.ElideRight
        color: Commons.Color.popups.text
        opacity: 0.6
        font.pixelSize: Style.font.caption
        text: stats.failed && !stats.result ? strings.t("error")
          : strings.tn("popup.summary", column.activeAgents).arg(Commons.I18n.formatNumber(stats.total)).arg(Commons.I18n.formatNumber(column.activeAgents))
      }
    }
    Rectangle {
      visible: !!guardState.status
      implicitWidth: pill.implicitWidth + Style.space(16)
      implicitHeight: pill.implicitHeight + Style.space(6)
      radius: height / 2
      color: Qt.alpha(guardState.enabled ? Commons.Color.accent : Commons.Color.popups.text, 0.12)
      Txt {
        id: pill
        anchors.centerIn: parent
        text: "● " + (guardState.enabled ? strings.t("popup.guardOn") : strings.t("popup.guardOff"))
        color: guardState.enabled ? Commons.Color.accent : Commons.Color.popups.text
        opacity: guardState.enabled ? 1 : 0.6
        font.pixelSize: Style.font.caption
      }
    }
  }

  // ---- one card per agent: total, guarded share, kinds of action
  Repeater {
    model: stats.agents

    Card {
      id: agentCard
      required property var modelData
      readonly property var kinds: Owl.categoryList(modelData.categories)
      Layout.fillWidth: true
      padding: Style.space(10)
      spacing: Style.space(6)

      RowLayout {
        Layout.fillWidth: true
        Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: column.agentColor(agentCard.modelData.id) }
        Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: agentCard.modelData.name; color: Commons.Color.popups.text; font.bold: true }
        Txt {
          visible: agentCard.modelData.flagged > 0
          text: strings.t("popup.guardedCount").arg(Commons.I18n.formatNumber(agentCard.modelData.flagged))
          color: Commons.Color.urgent
          font.pixelSize: Style.font.bodySmall
        }
        Txt { text: Commons.I18n.formatNumber(agentCard.modelData.total); color: Commons.Color.popups.text; font.pixelSize: Style.font.heading; font.bold: true }
      }

      // The four kinds of action, side by side in proportion.
      Row {
        Layout.fillWidth: true
        Layout.preferredHeight: Style.space(4)
        spacing: Style.space(2)
        visible: agentCard.modelData.total > 0
        Repeater {
          model: agentCard.kinds
          Rectangle {
            required property var modelData
            required property int index
            visible: modelData.count > 0
            height: parent.height
            radius: height / 2
            width: Math.max(height, (parent.width - parent.spacing * 3) * modelData.count / Math.max(1, agentCard.modelData.total))
            color: Qt.alpha(column.agentColor(agentCard.modelData.id), [1, 0.75, 0.55, 0.3][index])
          }
        }
      }

      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(14)
        Repeater {
          model: agentCard.kinds
          Txt {
            required property var modelData
            text: strings.t("category." + modelData.key) + " " + Commons.I18n.formatNumber(modelData.count)
            color: Commons.Color.popups.text
            opacity: 0.75
            font.pixelSize: Style.font.bodySmall
          }
        }
        Item { Layout.fillWidth: true }
      }
    }
  }

  // ---- the newest guarded actions
  Txt {
    Layout.topMargin: Style.space(2)
    text: strings.t("popup.guardedToday").toUpperCase()
    color: Commons.Color.popups.text
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.letterSpacing: 0.6
  }
  Txt {
    visible: column.guardedToday.length === 0
    text: strings.t("popup.nothingGuarded")
    color: Commons.Color.popups.text
    opacity: 0.6
  }
  Repeater {
    model: column.guardedToday

    Card {
      id: guardedRow
      required property var modelData
      Layout.fillWidth: true
      padding: Style.space(8)
      tinted: modelData.outcome === "block"
      tint: Commons.Color.urgent

      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)
        Chip { kind: guardedRow.modelData.outcome; label: Owl.actionLabel(strings, guardedRow.modelData.outcome) }
        ColumnLayout {
          Layout.fillWidth: true
          spacing: 0
          Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: Owl.sentence(strings, guardedRow.modelData); color: Commons.Color.popups.text }
          Txt { Layout.fillWidth: true; elide: Text.ElideMiddle; text: guardedRow.modelData.target; color: Commons.Color.popups.text; opacity: 0.7; font.pixelSize: Style.font.bodySmall }
        }
        Txt {
          Layout.alignment: Qt.AlignTop
          text: new Date(guardedRow.modelData.ts).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), Locale.ShortFormat)
          color: Commons.Color.popups.text
          opacity: 0.6
          font.pixelSize: Style.font.bodySmall
        }
      }
      MouseArea {
        parent: guardedRow
        anchors.fill: parent
        cursorShape: Qt.PointingHandCursor
        onClicked: column.openWindow("guarded", guardedRow.modelData.id)
      }
    }
  }

  Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(Commons.Color.popups.text, 0.1) }

  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(8)
    Button {
      Layout.fillWidth: true
      text: strings.t("popup.openActivity")
      bordered: true
      foreground: Commons.Color.popups.text
      onClicked: column.openWindow("activity", "")
    }
    Button {
      text: strings.t("popup.protected")
      foreground: Commons.Color.popups.text
      onClicked: column.openWindow("protected", "")
    }
  }
}
