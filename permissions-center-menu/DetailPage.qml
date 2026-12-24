import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Owl.js" as Owl

// Guarded actions: the list on the left, what happened on the right (the
// matched rule, the session, the tool call itself, what came around it).
// Details come from collect.py --event; all of it is agent or policy text,
// drawn as plain text.
RowLayout {
  id: root
  required property var stats
  property string eventId: ""
  property string backLabel: strings.t("detail.back")
  property var detail: null
  property bool failed: false
  signal back()
  signal editRule(string pattern)

  readonly property color fg: Commons.Color.foreground
  readonly property var item: {
    for (var i = 0; i < stats.guarded.length; i++) if (stats.guarded[i].id === root.eventId) return stats.guarded[i]
    return detail ? detail.event : null
  }

  spacing: Style.space(16)

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  onEventIdChanged: load()
  function load() {
    root.detail = null
    root.failed = false
    if (!/^[0-9]{10,16}-[0-9a-z]{1,12}$/.test(root.eventId)) return
    detailProc.running = false
    detailProc.command = ["python3", "-I", root.stats.scriptPath, "--event", root.eventId]
    detailProc.running = true
  }

  function bounded(value, limit) {
    return typeof value === "string" ? value.slice(0, limit) : ""
  }
  function sanitize(d) {
    if (!d || typeof d !== "object" || d.error) return null
    var around = []
    var src = Array.isArray(d.around) ? d.around.slice(0, 7) : []
    for (var i = 0; i < src.length; i++) {
      var a = src[i] || {}
      around.push({ ts: Number(a.ts) || 0, kind: a.kind === "tool" ? "tool" : a.kind === "message" ? "message" : "result",
                    name: bounded(a.name, 80), text: bounded(a.text, 400).replace(/\s+/g, " "), current: a.current === true })
    }
    var ev = root.stats.sanitizeGuarded(d.event)
    return {
      event: ev,
      input: bounded(d.input, 8000),
      cwd: bounded(d.cwd, 500),
      mode: bounded(d.mode, 60),
      session: d.session && typeof d.session === "object"
        ? { started: Number(d.session.started) || 0, actions: Math.min(Number(d.session.actions) || 0, 1e6) } : null,
      around: around,
      log: bounded(d.log, 500),
      logPath: typeof d.logPath === "string" && d.logPath.charAt(0) === "/" ? d.logPath.slice(0, 1000) : ""
    }
  }
  function timeText(ts, withSeconds) {
    return new Date(ts).toLocaleTimeString(Qt.locale(Commons.I18n.formatLocale), withSeconds ? "HH:mm:ss" : "HH:mm")
  }
  function whenText(ts) {
    var d = new Date(ts), now = new Date()
    if (d.toDateString() === now.toDateString()) return strings.t("detail.today").arg(timeText(ts, true))
    return d.toLocaleDateString(Qt.locale(Commons.I18n.formatLocale), "ddd d MMM") + " " + timeText(ts, true)
  }

  Process {
    id: detailProc
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = null
        try { parsed = JSON.parse(text) } catch (e) { parsed = null }
        root.detail = root.sanitize(parsed)
        root.failed = root.detail === null
      }
    }
  }
  Process { id: opener }

  component Head: Txt {
    opacity: 0.55
    font.pixelSize: Style.font.caption
    font.bold: true
    font.capitalization: Font.AllUppercase
    font.letterSpacing: 0.5
  }

  // ---- the list
  ColumnLayout {
    Layout.preferredWidth: root.width * 0.38
    Layout.maximumWidth: root.width * 0.38
    Layout.alignment: Qt.AlignTop
    spacing: Style.space(8)
    Txt {
      text: "‹ " + root.backLabel
      color: Commons.Color.accent
      MouseArea { anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.back() }
    }
    Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; text: strings.t("detail.title"); font.pixelSize: Style.font.display; font.bold: true }
    Txt {
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      opacity: 0.6
      font.pixelSize: Style.font.bodySmall
      text: root.stats.hours === 168 ? strings.t("detail.subtitle7") : strings.t("detail.subtitle24")
    }
    Txt { visible: root.stats.guarded.length === 0; opacity: 0.6; text: strings.t("activity.nothingGuarded") }
    Repeater {
      model: root.stats.guarded.slice(0, 100)
      Card {
        id: entry
        required property var modelData
        readonly property bool chosen: modelData.id === root.eventId
        Layout.fillWidth: true
        padding: Style.space(10)
        spacing: Style.space(4)
        tinted: chosen
        tint: Commons.Color.accent
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(8)
          Chip { kind: entry.modelData.outcome; label: Owl.actionLabel(strings, entry.modelData.outcome) }
          Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: Owl.agentName(strings, entry.modelData.agent); font.pixelSize: Style.font.bodySmall; opacity: 0.8 }
          Txt { text: root.timeText(entry.modelData.ts, false); font.pixelSize: Style.font.bodySmall; opacity: 0.6 }
        }
        Txt { Layout.fillWidth: true; elide: Text.ElideMiddle; text: entry.modelData.target; font.pixelSize: Style.font.bodySmall }
        MouseArea { parent: entry; anchors.fill: parent; cursorShape: Qt.PointingHandCursor; onClicked: root.eventId = entry.modelData.id }
      }
    }
  }

  // ---- what happened
  ColumnLayout {
    Layout.fillWidth: true
    Layout.alignment: Qt.AlignTop
    spacing: Style.space(14)

    Txt { visible: !root.item; opacity: 0.6; text: strings.t("detail.pick") }

    ColumnLayout {
      visible: !!root.item
      Layout.fillWidth: true
      spacing: Style.space(6)
      RowLayout {
        spacing: Style.space(8)
        Chip { kind: root.item ? root.item.outcome : "block"; label: root.item ? Owl.actionLabel(strings, root.item.outcome) : "" }
        Txt { text: root.item ? root.whenText(root.item.ts) : ""; opacity: 0.6; font.pixelSize: Style.font.bodySmall }
      }
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; text: root.item ? Owl.sentence(strings, root.item) : ""; font.pixelSize: Style.font.heading; font.bold: true }
      Txt { Layout.fillWidth: true; wrapMode: Text.WrapAnywhere; text: root.item ? root.item.target : ""; font.pixelSize: Style.font.title; color: Commons.Color.accent }
      Txt { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.75; text: root.item ? Owl.explanation(strings, root.item) : "" }
    }

    // Matched rule
    Card {
      visible: !!root.item
      Layout.fillWidth: true
      tinted: !!root.item && root.item.outcome === "block"
      tint: Commons.Color.urgent
      Head { text: strings.t("detail.matchedRule") }
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(10)
        ColumnLayout {
          Layout.fillWidth: true
          spacing: Style.space(2)
          Txt { Layout.fillWidth: true; elide: Text.ElideRight; text: root.item ? (root.item.rule.name || root.item.rule.pattern) : ""; font.bold: true }
          Txt { Layout.fillWidth: true; elide: Text.ElideMiddle; text: root.item ? root.item.rule.pattern : ""; opacity: 0.7; font.pixelSize: Style.font.bodySmall }
        }
        Chip { kind: root.item ? root.item.rule.action : "block"; label: root.item ? Owl.actionLabel(strings, root.item.rule.action) : "" }
        Button {
          visible: !!root.item && !root.item.rule.builtin
          text: strings.t("detail.editRule")
          bordered: true
          onClicked: root.editRule(root.item.rule.pattern)
        }
      }
    }

    Txt { visible: !!root.item && detailProc.running; opacity: 0.6; text: strings.t("detail.loading") }

    // Session
    Card {
      visible: !!root.item && !detailProc.running && !!root.detail
      Layout.fillWidth: true
      Head { text: strings.t("detail.session") }
      Txt {
        Layout.fillWidth: true
        elide: Text.ElideMiddle
        text: root.detail && root.item ? (root.detail.cwd ? strings.t("detail.sessionIn").arg(Owl.agentName(strings, root.item.agent)).arg(root.detail.cwd) : Owl.agentName(strings, root.item.agent)) : ""
        font.bold: true
      }
      Txt {
        visible: !!root.detail && !!root.detail.session && root.detail.session.started > 0
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.7
        font.pixelSize: Style.font.bodySmall
        text: root.detail && root.detail.session
          ? strings.tn("detail.started", root.detail.session.actions).arg(root.whenText(root.detail.session.started)).arg(Commons.I18n.formatNumber(root.detail.session.actions)) : ""
      }
      Txt {
        visible: !!root.detail && root.detail.mode !== ""
        opacity: 0.7
        font.pixelSize: Style.font.bodySmall
        text: root.detail ? strings.t("detail.mode").arg(root.detail.mode) : ""
      }
      Txt { visible: !!root.detail && !root.detail.session; Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.bodySmall; text: strings.t("detail.noSession") }
    }

    // The tool call
    Card {
      visible: !!root.item && !detailProc.running && !!root.detail
      Layout.fillWidth: true
      Head { text: strings.t("detail.toolCall") }
      Txt { text: root.item ? root.item.tool : ""; font.bold: true }
      Rectangle {
        visible: !!root.detail && root.detail.input !== ""
        Layout.fillWidth: true
        implicitHeight: inputText.implicitHeight + Style.space(16)
        radius: Style.space(4)
        color: Qt.alpha(root.fg, 0.05)
        Txt {
          id: inputText
          anchors.fill: parent
          anchors.margins: Style.space(8)
          wrapMode: Text.WrapAnywhere
          maximumLineCount: 30
          elide: Text.ElideRight
          text: root.detail ? root.detail.input : ""
          font.pixelSize: Style.font.bodySmall
        }
      }
      Txt { visible: !!root.detail && root.detail.input === ""; Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.6; font.pixelSize: Style.font.bodySmall; text: strings.t("detail.noInput") }
    }

    // Around it in the session
    Card {
      visible: !!root.detail && root.detail.around.length > 0 && !detailProc.running
      Layout.fillWidth: true
      Head { text: strings.t("detail.around") }
      Repeater {
        model: root.detail ? root.detail.around : []
        RowLayout {
          required property var modelData
          Layout.fillWidth: true
          spacing: Style.space(10)
          Txt { Layout.preferredWidth: root.width * 0.55 * 0.16; text: modelData.ts ? root.timeText(modelData.ts, true) : ""; opacity: 0.55; font.pixelSize: Style.font.bodySmall }
          Rectangle {
            Layout.alignment: Qt.AlignVCenter
            implicitWidth: Style.space(6)
            implicitHeight: Style.space(6)
            radius: width / 2
            color: modelData.current ? (root.item && root.item.outcome === "block" ? Commons.Color.urgent : Commons.Color.warning) : Qt.alpha(root.fg, 0.3)
          }
          Txt {
            Layout.preferredWidth: root.width * 0.55 * 0.14
            elide: Text.ElideRight
            text: modelData.kind === "message" ? strings.t("detail.message") : modelData.name
            font.bold: modelData.current
            font.pixelSize: Style.font.bodySmall
            opacity: modelData.kind === "message" ? 0.6 : 1
          }
          Txt {
            Layout.fillWidth: true
            elide: Text.ElideRight
            text: modelData.text + (modelData.current && root.item ? strings.t("detail.current." + root.item.outcome) : "")
            font.bold: modelData.current
            font.pixelSize: Style.font.bodySmall
            opacity: modelData.current ? 1 : 0.75
          }
        }
      }
    }

    RowLayout {
      visible: !!root.detail && root.detail.logPath !== ""
      Layout.fillWidth: true
      Button {
        text: strings.t("detail.openLog")
        iconText: "󰈔"
        bordered: true
        onClicked: { opener.command = ["xdg-open", root.detail.logPath]; opener.running = true }
      }
      Txt { Layout.fillWidth: true; elide: Text.ElideMiddle; text: root.detail ? root.detail.log : ""; opacity: 0.5; font.pixelSize: Style.font.caption }
    }
  }
}
