import QtQuick
import QtQuick.Controls
import QtQuick.Effects
import QtQuick.Layouts
import Quickshell
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// The window: a sidebar with the live Tool calls, Activity, Swarm, Agents and Govern
// pages, plus the guarded-action detail page they lead to. Opened from the popup, a guard
// notification, or a middle click on the bar widget, through the shell's
// panel loader, with a payload such as {"page":"guarded","event":"<id>"}.
Item {
  id: root

  property var shell: null
  property bool closingFromHost: false
  property string page: "live"         // live | activity | swarm | agents | harness | protected | guarded
  property string harnessId: "claude"  // the harness on the harness page: claude | codex | another agent's id
  property string instanceId: ""       // the instance picked there, or "" for all
  property string returnPage: "activity"   // where the detail page's Back goes

  function open(payloadJson) {
    closingFromHost = false
    var payload = {}
    try { payload = JSON.parse(payloadJson || "{}") || {} } catch (e) { payload = {} }
    if (["live", "protected", "activity", "swarm", "agents", "guarded"].indexOf(payload.page) !== -1) root.page = payload.page
    else root.page = "live"
    if (payload.page === "harness" && typeof payload.agent === "string") root.openAgent(payload.agent)
    if (payload.page === "guarded" && typeof payload.event === "string") { detail.eventId = payload.event.slice(0, 40); root.returnPage = "activity" }
    window.visible = true
    toolStats.refresh()
    guardState.refresh()
    scroll.ScrollBar.vertical.position = 0
    Qt.callLater(function() { keys.forceActiveFocus() })
  }

  function close() {
    closingFromHost = true
    window.visible = false
    closingFromHost = false
  }

  function requestClose() {
    if (root.shell && typeof root.shell.hide === "function") root.shell.hide("thomas.tool-calls")
    else window.visible = false
  }

  // A harness's page, for the harness itself ("claude") or with one of its
  // instances picked ("claude:…").
  function openAgent(id) {
    id = String(id).slice(0, 200)
    var harness = id.split(":")[0]
    root.harnessId = harness === "codex" || guardState.agents[harness] ? harness : "claude"
    root.instanceId = id.indexOf(":") === -1 ? "" : id
    root.go("harness")
  }

  function go(page) {
    if (page === "guarded" && root.page !== "guarded") root.returnPage = root.page
    root.page = page
    scroll.ScrollBar.vertical.position = 0
  }

  readonly property color fg: Commons.Color.foreground

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }
  ToolStats { id: toolStats }
  AgentsFeed {
    id: agentsFeed
    active: window.visible && (root.page === "agents" || root.page === "harness")
  }
  DiscoverFeed {
    id: discoverFeed
    active: window.visible && root.page === "agents"
  }
  LiveFeed {
    id: agentFeed
    agent: root.instanceId || root.harnessId
    active: window.visible && root.page === "harness" && !harnessPage.paused
  }
  SwarmFeed {
    id: swarmFeed
    active: window.visible && root.page === "swarm"
  }
  LiveFeed {
    id: liveFeed
    active: window.visible && root.page === "live" && !livePage.paused
  }
  GuardState {
    id: guardState
    onChanged: toolStats.refresh()
  }

  // Live while the window is up, idle while it's hidden.
  Timer {
    interval: 60 * 1000
    running: window.visible
    repeat: true
    onTriggered: toolStats.refresh()
  }

  component NavItem: Rectangle {
    id: nav
    property string pageName: ""
    property string label: ""
    property string glyph: ""
    property int badge: 0
    property var also: []              // other pages that count as this one: a harness's page for Agents
    readonly property bool chosen: root.page === pageName || also.indexOf(root.page) !== -1
      || (root.page === "guarded" && (root.returnPage === pageName || also.indexOf(root.returnPage) !== -1))
    Layout.fillWidth: true
    implicitHeight: navRow.implicitHeight + Style.space(14)
    radius: Style.space(5)
    color: chosen ? Qt.alpha(Commons.Color.accent, 0.14) : navArea.containsMouse ? Qt.alpha(root.fg, 0.05) : "transparent"
    RowLayout {
      id: navRow
      anchors.fill: parent
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(8)
      Txt { text: nav.glyph; color: nav.chosen ? Commons.Color.accent : root.fg; font.pixelSize: Style.font.title }
      Txt { Layout.fillWidth: true; text: nav.label; color: nav.chosen ? Commons.Color.accent : root.fg; font.bold: nav.chosen }
      Txt { visible: nav.badge > 0; text: Commons.I18n.formatNumber(nav.badge); color: Commons.Color.urgent; font.pixelSize: Style.font.bodySmall; font.bold: true }
    }
    MouseArea { id: navArea; anchors.fill: parent; hoverEnabled: true; cursorShape: Qt.PointingHandCursor; onClicked: root.go(nav.pageName) }
  }

  FloatingWindow {
    id: window
    // Fixed, untranslated: a Hyprland window rule can float it by this title.
    title: "Agent tool calls"
    color: Commons.Color.background
    implicitWidth: 1180
    implicitHeight: 900
    minimumSize: Qt.size(760, 480)

    onVisibleChanged: {
      if (!visible && !root.closingFromHost && root.shell && typeof root.shell.hide === "function")
        root.shell.hide("thomas.tool-calls")
    }

    Item {
      id: keys
      anchors.fill: parent
      focus: true
      Keys.onPressed: function(event) {
        if (event.key === Qt.Key_Escape) {
          if (root.page === "guarded") root.go(root.returnPage)
          else if (root.page === "harness") root.go("agents")
          else root.requestClose()
          event.accepted = true
        } else if (event.key === Qt.Key_Q) { root.requestClose(); event.accepted = true }
        else if (event.key === Qt.Key_R) { toolStats.refresh(); guardState.refresh(); event.accepted = true }
        else if (event.key === Qt.Key_PageDown || event.key === Qt.Key_End || event.key === Qt.Key_PageUp || event.key === Qt.Key_Home) {
          var bar = scroll.ScrollBar.vertical
          var step = event.key === Qt.Key_PageDown ? bar.size * 0.9 : event.key === Qt.Key_PageUp ? -bar.size * 0.9 : event.key === Qt.Key_End ? 1 : -1
          bar.position = Math.max(0, Math.min(1 - bar.size, bar.position + step))
          event.accepted = true
        }
      }

      RowLayout {
        anchors.fill: parent
        spacing: 0

        // ---- sidebar
        Rectangle {
          Layout.fillHeight: true
          Layout.preferredWidth: Style.space(230)
          color: Qt.alpha(root.fg, 0.03)
          Rectangle { anchors.right: parent.right; width: 1; height: parent.height; color: Qt.alpha(root.fg, 0.08) }

          ColumnLayout {
            anchors.fill: parent
            anchors.margins: Style.space(14)
            spacing: Style.space(4)

            RowLayout {
              Layout.bottomMargin: Style.space(14)
              spacing: Style.space(8)
              Image {
                Layout.preferredWidth: Style.space(22) * 91 / 96
                Layout.preferredHeight: Style.space(22)
                source: Qt.resolvedUrl("owl.svg")
                sourceSize.width: width * 2
                sourceSize.height: height * 2
                layer.enabled: true
                layer.effect: MultiEffect { brightness: 1.0; colorization: 1.0; colorizationColor: Commons.Color.accent }
              }
              Txt { text: strings.t("nav.title"); font.pixelSize: Style.font.heading; font.bold: true }
            }

            NavItem { pageName: "live"; label: strings.t("nav.live"); glyph: "󰑮" }
            NavItem { pageName: "activity"; label: strings.t("nav.activity"); glyph: "󰄨"; badge: toolStats.guarded.length }
            NavItem { pageName: "swarm"; label: strings.t("nav.swarm"); glyph: "󱁉" }
            NavItem { pageName: "agents"; also: ["harness"]; label: strings.t("nav.agents"); glyph: "󰚩" }
            NavItem { pageName: "protected"; label: strings.t("nav.protected"); glyph: "󰒃" }

            Item { Layout.fillHeight: true }

            // Guard status
            Card {
              Layout.fillWidth: true
              padding: Style.space(10)
              spacing: Style.space(2)
              visible: !!guardState.status
              Txt {
                text: "● " + (guardState.enabled ? strings.t("nav.guardOn") : strings.t("nav.guardOff"))
                color: guardState.enabled ? Commons.Color.accent : root.fg
                opacity: guardState.enabled ? 1 : 0.7
                font.bold: true
              }
              Txt {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                opacity: 0.6
                font.pixelSize: Style.font.caption
                text: guardState.rules.length ? strings.tn("nav.rules", guardState.rules.length).arg(guardState.rules.length) : strings.t("nav.noRules")
              }
            }
            Txt {
              Layout.fillWidth: true
              Layout.topMargin: Style.space(6)
              wrapMode: Text.Wrap
              opacity: 0.45
              font.pixelSize: Style.font.caption
              text: strings.t("nav.reads")
            }
          }
        }

        // ---- the page
        ScrollView {
          id: scroll
          Layout.fillWidth: true
          Layout.fillHeight: true
          contentWidth: availableWidth
          clip: true

          Item {
            width: scroll.availableWidth
            implicitHeight: pages.implicitHeight + Style.space(56)

            ColumnLayout {
              id: pages
              x: Style.space(28)
              y: Style.space(28)
              width: parent.width - Style.space(56)

              LivePage {
                id: livePage
                visible: root.page === "live"
                Layout.fillWidth: true
                feed: liveFeed
                onOpenGuarded: function(eventId) { detail.eventId = eventId; root.go("guarded") }
              }
              ActivityPage {
                visible: root.page === "activity"
                Layout.fillWidth: true
                stats: toolStats
                onOpenGuarded: function(eventId) { detail.eventId = eventId; root.go("guarded") }
              }
              AgentsPage {
                visible: root.page === "agents"
                Layout.fillWidth: true
                feed: agentsFeed
                discover: discoverFeed
                guard: guardState
                onOpenHarness: function(id) { root.openAgent(id) }
              }
              HarnessPage {
                id: harnessPage
                visible: root.page === "harness"
                Layout.fillWidth: true
                agents: agentsFeed
                feed: agentFeed
                guard: guardState
                harnessId: root.harnessId
                instanceId: root.instanceId
                onPick: function(id) { root.instanceId = id }
                onBack: root.go("agents")
                onOpenAgent: function(id) { root.openAgent(id) }
                onOpenGuarded: function(eventId) { detail.eventId = eventId; root.go("guarded") }
              }
              SwarmPage {
                onOpenAgent: function(id) { root.openAgent(id) }
                visible: root.page === "swarm"
                Layout.fillWidth: true
                feed: swarmFeed
                viewHeight: scroll.availableHeight - Style.space(56)
              }
              ProtectedPage {
                id: protectedPage
                visible: root.page === "protected"
                Layout.fillWidth: true
                guard: guardState
                stats: toolStats
              }
              DetailPage {
                id: detail
                visible: root.page === "guarded"
                Layout.fillWidth: true
                stats: toolStats
                backLabel: root.returnPage === "live" ? strings.t("nav.live")
                  : root.returnPage === "harness" ? harnessPage.name : strings.t("detail.back")
                onBack: root.go(root.returnPage)
                onEditRule: function(pattern) { protectedPage.highlightPattern = pattern; root.go("protected") }
              }
            }
          }
        }
      }
    }
  }
}
