import QtQuick
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// The window's Activity page: totals per agent, the stacked chart of actions
// over time, each agent's most used tools, the guarded actions and each
// agent's permission settings.
ColumnLayout {
  id: root
  required property var stats
  signal openGuarded(string eventId)

  readonly property color fg: Commons.Color.foreground
  readonly property color red: Commons.Color.urgent
  readonly property var result: stats.result
  readonly property int buckets: result ? result.agents.length ? result.agents[0].hourly.length : (result.hours / result.bucketHours) : 24
  readonly property var bucketTotals: {
    var totals = []
    for (var i = 0; i < root.buckets; i++) {
      var n = 0, g = 0
      for (var a = 0; a < stats.agents.length; a++) { n += stats.agents[a].hourly[i] || 0; g += stats.agents[a].flaggedHourly[i] || 0 }
      totals.push({ total: n, guarded: Math.min(g, n) })
    }
    return totals
  }
  readonly property int maxBucket: Math.max.apply(null, bucketTotals.map(function(b) { return b.total }).concat([1]))
  readonly property var counts: {
    var c = { block: 0, ask: 0, flag: 0 }
    for (var i = 0; i < stats.guarded.length; i++) c[stats.guarded[i].outcome]++
    return c
  }
  property bool showAllPermissions: false

  spacing: Style.space(18)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  function agentColor(id) { return id === "codex" ? Commons.Color.warning : Commons.Color.accent }
  function hourText(h) { return (h < 10 ? "0" : "") + h + ":00" }
  function timeText(ts, withSeconds) {
    return new Date(ts).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), withSeconds ? "HH:mm:ss" : "HH:mm")
  }
  function dayText(ts) { return new Date(ts).toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd") }
  function bucketStart(i) {
    if (!root.result) return 0
    var span = root.result.bucketHours * 3600 * 1000
    var end = Math.floor(root.result.generatedAt / span) * span + span
    return end - (root.buckets - i) * span
  }
  function startText() {
    if (!root.result) return ""
    var start = root.result.generatedAt - root.result.hours * 3600 * 1000
    if (root.result.hours === 168) return dayText(start) + " " + timeText(start)
    return strings.t("activity.yesterday").arg(timeText(start))
  }

  component Heading: Txt {
    font.pixelSize: Style.font.title
    font.bold: true
  }
  component ColumnHead: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
    elide: Text.ElideRight
  }
  component Link: Txt {
    id: link
    signal activated()
    color: Commons.Color.accent
    font.underline: linkArea.containsMouse
    MouseArea { id: linkArea; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: link.activated() }
  }

  // ---- header
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    ColumnLayout {
      Layout.fillWidth: true
      spacing: Style.space(2)
      Txt { text: strings.t("activity.title"); font.pixelSize: Style.font.display; font.bold: true }
      Txt {
        Layout.fillWidth: true
        elide: Text.ElideRight
        opacity: 0.6
        font.pixelSize: Style.font.bodySmall
        text: root.result ? strings.t("activity.subtitle").arg(root.startText()) : (root.stats.failed ? strings.t("error") : "")
      }
    }
    Segmented {
      options: [{ value: "24", label: strings.t("activity.24h") }, { value: "168", label: strings.t("activity.7d") }]
      value: String(root.stats.hours)
      onPicked: function(value) { root.stats.hours = Number(value) }
    }
    Button {
      iconText: "󰑐"
      iconSpinning: root.stats.loading
      tooltipText: strings.t("refresh")
      onClicked: root.stats.refresh()
    }
  }

  // ---- totals
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Repeater {
      model: root.stats.agents
      Card {
        required property var modelData
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        spacing: Style.space(4)
        RowLayout {
          spacing: Style.space(6)
          Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: root.agentColor(modelData.id) }
          Txt { text: modelData.name; opacity: 0.8 }
        }
        Txt { text: Commons.I18n.formatNumber(modelData.total); font.pixelSize: Style.font.display; font.bold: true }
        Txt {
          Layout.fillWidth: true
          wrapMode: Text.Wrap
          opacity: 0.6
          font.pixelSize: Style.font.bodySmall
          text: modelData.busiestHour >= 0
            ? strings.tn("activity.sessionsBusiest", modelData.sessions).arg(Commons.I18n.formatNumber(modelData.sessions)).arg(root.hourText(modelData.busiestHour))
            : strings.t("activity.noCalls")
        }
      }
    }
    Card {
      Layout.fillWidth: true
      Layout.preferredWidth: 1
      tinted: root.stats.guarded.length > 0
      tint: root.red
      spacing: Style.space(4)
      RowLayout {
        spacing: Style.space(6)
        Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: root.red }
        Txt { text: strings.t("activity.guarded"); opacity: 0.8 }
      }
      Txt {
        text: Commons.I18n.formatNumber(root.stats.guarded.length)
        font.pixelSize: Style.font.display
        font.bold: true
        color: root.stats.guarded.length > 0 ? root.red : root.fg
      }
      Txt {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.6
        font.pixelSize: Style.font.bodySmall
        text: strings.t("activity.guardedSplit").arg(root.counts.block).arg(root.counts.ask).arg(root.counts.flag)
      }
    }
  }

  // ---- actions over time, stacked per agent, guarded share on top
  Card {
    Layout.fillWidth: true
    spacing: Style.space(10)
    RowLayout {
      Layout.fillWidth: true
      spacing: Style.space(14)
      Heading {
        Layout.fillWidth: true
        text: root.result && root.result.bucketHours === 6 ? strings.t("activity.per6Hours") : strings.t("activity.perHour")
      }
      Repeater {
        model: root.stats.agents
        RowLayout {
          required property var modelData
          spacing: Style.space(5)
          Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: root.agentColor(modelData.id) }
          Txt { text: modelData.name; opacity: 0.75; font.pixelSize: Style.font.bodySmall }
        }
      }
      RowLayout {
        spacing: Style.space(5)
        Rectangle { implicitWidth: Style.space(8); implicitHeight: Style.space(8); radius: Style.space(2); color: root.red }
        Txt { text: strings.t("activity.legendGuarded"); opacity: 0.75; font.pixelSize: Style.font.bodySmall }
      }
    }

    RowLayout {
      Layout.fillWidth: true
      spacing: Style.space(8)
      // Y axis: max, half, zero.
      Item {
        Layout.preferredWidth: Style.space(32)
        Layout.preferredHeight: chart.height
        Repeater {
          model: [1, 0.5, 0]
          Txt {
            required property real modelData
            anchors.right: parent.right
            y: (1 - modelData) * (parent.height - height)
            text: Commons.I18n.formatNumber(Math.round(root.maxBucket * modelData))
            opacity: 0.5
            font.pixelSize: Style.font.caption
          }
        }
      }
      Item {
        id: chart
        Layout.fillWidth: true
        Layout.preferredHeight: Style.space(150)
        Repeater {
          model: [1, 0.5, 0]
          Rectangle {
            required property real modelData
            width: chart.width
            height: 1
            y: (1 - modelData) * (chart.height - 1)
            color: Qt.alpha(root.fg, 0.08)
          }
        }
        Row {
          id: columns
          anchors.fill: parent
          spacing: Style.space(3)
          readonly property real barWidth: (width - spacing * (root.buckets - 1)) / Math.max(1, root.buckets)
          Repeater {
            model: root.buckets
            Item {
              id: bucket
              required property int index
              readonly property var totals: root.bucketTotals[index] || ({ total: 0, guarded: 0 })
              width: columns.barWidth
              height: columns.height
              Column {
                anchors.bottom: parent.bottom
                width: parent.width
                // Agents bottom-up in list order, so the first agent sits at the base.
                Repeater {
                  model: root.stats.agents.slice().reverse()
                  Rectangle {
                    required property var modelData
                    readonly property int n: modelData.hourly[bucket.index] || 0
                    width: parent.width
                    height: n > 0 ? Math.max(1, columns.height * n / root.maxBucket) : 0
                    color: root.agentColor(modelData.id)
                  }
                }
              }
              Rectangle {
                visible: bucket.totals.guarded > 0
                anchors.bottom: parent.bottom
                anchors.bottomMargin: Math.max(0, columns.height * bucket.totals.total / root.maxBucket - height)
                width: parent.width
                height: Math.max(Style.space(2), columns.height * bucket.totals.guarded / root.maxBucket)
                color: root.red
              }
            }
          }
        }
      }
    }
    // X axis: every third hour, or the start of each day.
    Item {
      Layout.fillWidth: true
      Layout.leftMargin: Style.space(40)
      Layout.preferredHeight: Style.space(14)
      Repeater {
        model: root.buckets
        Txt {
          required property int index
          readonly property real ts: root.bucketStart(index)
          readonly property bool shown: root.result && (root.result.bucketHours === 1 ? new Date(ts).getHours() % 3 === 0 : new Date(ts).getHours() < 6)
          visible: shown
          x: (parent.width / root.buckets) * index
          text: root.result && root.result.bucketHours === 1 ? root.timeText(ts) : root.dayText(ts)
          opacity: 0.5
          font.pixelSize: Style.font.caption
        }
      }
    }
  }

  // ---- most used tools per agent
  RowLayout {
    Layout.fillWidth: true
    spacing: Style.space(12)
    Repeater {
      model: root.stats.agents
      Card {
        id: toolCard
        required property var modelData
        readonly property int maxTool: modelData.tools.length > 0 ? modelData.tools[0].count : 1
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        Layout.alignment: Qt.AlignTop
        spacing: Style.space(4)
        Heading { text: strings.t("activity.mostUsed").arg(toolCard.modelData.name) }
        Txt { visible: toolCard.modelData.total === 0; opacity: 0.6; text: strings.t("activity.noCalls") }
        Repeater {
          model: toolCard.modelData.tools.slice(0, 12)
          RowLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: Style.space(10)
            Txt { Layout.preferredWidth: toolCard.width * 0.36; elide: Text.ElideRight; text: modelData.name; font.pixelSize: Style.font.bodySmall }
            Item {
              Layout.fillWidth: true
              Layout.preferredHeight: Style.space(6)
              Rectangle { anchors.fill: parent; radius: height / 2; color: Qt.alpha(root.fg, 0.08) }
              Rectangle {
                height: parent.height
                radius: height / 2
                width: Math.max(height, parent.width * modelData.count / toolCard.maxTool)
                color: root.agentColor(toolCard.modelData.id)
                // This tool's guarded share, at the bar's end.
                Rectangle {
                  anchors.right: parent.right
                  height: parent.height
                  radius: parent.radius
                  visible: modelData.flagged > 0
                  width: modelData.count > 0 ? Math.max(Style.space(4), parent.width * modelData.flagged / modelData.count) : 0
                  color: root.red
                }
              }
            }
            Txt { Layout.preferredWidth: Style.space(44); horizontalAlignment: Text.AlignRight; text: Commons.I18n.formatNumber(modelData.count); font.pixelSize: Style.font.bodySmall }
          }
        }
        Txt {
          readonly property int rest: toolCard.modelData.otherTools + toolCard.modelData.tools.slice(12).reduce(function(s, t) { return s + t.count }, 0)
          visible: rest > 0
          opacity: 0.55
          font.pixelSize: Style.font.bodySmall
          text: strings.tn("otherTools", rest).arg(Commons.I18n.formatNumber(rest))
        }
      }
    }
  }

  // ---- guarded actions
  RowLayout {
    Layout.fillWidth: true
    Heading { Layout.fillWidth: true; text: strings.t("activity.guardedTitle") }
    Link {
      visible: root.stats.guarded.length > 0
      text: strings.t("activity.seeWhatHappened")
      onActivated: root.openGuarded(root.stats.guarded[0].id)
    }
  }
  Card {
    Layout.fillWidth: true
    spacing: Style.space(8)
    Txt { visible: root.stats.guarded.length === 0; opacity: 0.6; text: strings.t("activity.nothingGuarded") }
    RowLayout {
      visible: root.stats.guarded.length > 0
      Layout.fillWidth: true
      spacing: Style.space(12)
      ColumnHead { Layout.preferredWidth: root.width * 0.1; text: strings.t("col.time") }
      ColumnHead { Layout.preferredWidth: root.width * 0.09; text: strings.t("col.rule") }
      ColumnHead { Layout.preferredWidth: root.width * 0.14; text: strings.t("col.agent") }
      ColumnHead { Layout.fillWidth: true; text: strings.t("col.action") }
      ColumnHead { Layout.preferredWidth: root.width * 0.17; text: strings.t("col.outcome") }
    }
    Repeater {
      model: root.stats.guarded.slice(0, 50)
      ColumnLayout {
        required property var modelData
        Layout.fillWidth: true
        spacing: Style.space(8)
        Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Qt.alpha(root.fg, 0.08) }
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(12)
          Txt {
            Layout.preferredWidth: root.width * 0.1
            text: (root.stats.hours === 168 ? root.dayText(modelData.ts) + " " : "") + root.timeText(modelData.ts)
            font.pixelSize: Style.font.bodySmall
          }
          Item {
            Layout.preferredWidth: root.width * 0.09
            implicitHeight: chip.implicitHeight
            Chip { id: chip; kind: modelData.outcome; label: Owl.actionLabel(strings, modelData.outcome) }
          }
          Txt { Layout.preferredWidth: root.width * 0.14; elide: Text.ElideRight; text: Owl.agentName(strings, modelData.agent); font.pixelSize: Style.font.bodySmall }
          Link {
            Layout.fillWidth: true
            elide: Text.ElideMiddle
            text: modelData.tool + " " + modelData.target
            font.pixelSize: Style.font.bodySmall
            onActivated: root.openGuarded(modelData.id)
          }
          Txt { Layout.preferredWidth: root.width * 0.17; elide: Text.ElideRight; text: Owl.outcomeText(strings, modelData); font.pixelSize: Style.font.bodySmall; opacity: 0.8 }
        }
      }
    }
  }

  // ---- permission settings
  ColumnLayout {
    Layout.fillWidth: true
    spacing: Style.space(2)
    Heading { text: strings.t("perms.title") }
    Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.bodySmall; text: strings.t("perms.subtitle") }
  }
  PermissionsTable {
    Layout.fillWidth: true
    agents: root.stats.agents
  }
  Link {
    text: root.showAllPermissions ? strings.t("perms.hideAll") : strings.t("perms.showAll")
    onActivated: root.showAllPermissions = !root.showAllPermissions
  }
  Repeater {
    model: root.showAllPermissions ? root.stats.agents : []
    Card {
      required property var modelData
      Layout.fillWidth: true
      visible: modelData.permissions !== null
      Heading { text: modelData.name }
      Permissions {
        Layout.fillWidth: true
        permissions: modelData.permissions || ({ settings: [], rules: [], projects: [], projectKey: "mode", hooks: 0 })
      }
    }
  }
}
