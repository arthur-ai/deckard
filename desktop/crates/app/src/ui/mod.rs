//! The app: the window (first run, then the agents, sources and settings), and what keeps
//! running without it.
//!
//! [`AppState`] lives for the whole process, so closing the window loses nothing: the
//! scheduler keeps scanning on its own threads and the tray icon stays. Everything outside
//! GPUI's main thread (the tray, other launches, the scheduler's notices, notification
//! clicks) sends a [`Cmd`] down one channel, which a task on the main thread drains.
//!
//! On Linux the app drops its display connection, and with it the GPU, while no window is
//! open, and reconnects to open one (GPUI's headless windowing mode).

mod agents;
mod govern;
mod inbox;
mod mcp;
mod onboarding;
mod destination;
mod settings;
mod sources;
mod theme;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use deckard_core::schedule::{Notice, ScanKey, ScanState, ScanStatus, Scheduler};
use deckard_core::secrets::SecretStore;
use deckard_store::{LocalScanRecord, Overview, ScanNews, Store};
use gpui_kit::component::{
    IndexPath,
    button::Button,
    input::{InputEvent, InputState},
    tooltip::Tooltip,
    notification::Notification,
    select::{SelectEvent, SelectState},
    scroll::ScrollableElement as _,
    table::{TableEvent, TableState},
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use smol::channel::Receiver;

use crate::engine::{self, Sources};
use crate::instance::Guard;
use crate::notify::{self, Click};
use crate::paths::{Paths, Settings};
use crate::tray::Tray;
use crate::demo::{self, Demo};
use crate::{Cmd, fmt, pipeline};

use agents::AgentsTable;
use destination::DestinationPanel;
use sources::SourcesPanel;

const EVERY_KIND: &str = "Every kind";
const EVERY_SOURCE: &str = "Every source";

/// Where the viewer's banner sends people.
const CTA_URL: &str = "https://www.arthur.ai/book-demo?utm_source=deckard&utm_medium=product&utm_campaign=deckard-cta-banner";

/// The Wayland app id and the desktop file's name.
pub const APP_ID: &str = "ai.arthur.deckard";

/// What `main` hands the app.
pub struct Launch {
    pub paths: Paths,
    pub guard: Guard,
    pub keychain: crate::Keychain,
    /// Start with no window, as launch at login does.
    pub background: bool,
    /// Running as a demo, in this throwaway folder.
    pub demo: Option<(Demo, demo::Folder)>,
}

// ---------------------------------------------------------------- app-wide state

pub struct AppState {
    pub paths: Paths,
    pub sources: Arc<dyn Sources>,
    secrets: Arc<dyn SecretStore>,
    /// Where credentials are kept, as the user reads it, and what to warn about that.
    pub keychain: String,
    pub keychain_warning: Option<String>,
    /// Where the scheduler sends its notices; `None` in tests, which never start one.
    notices: Option<std::sync::mpsc::Sender<Notice>>,
    scheduler: Option<Scheduler>,
    pub scheduler_error: Option<String>,
    pub statuses: Vec<ScanStatus>,
    /// Whether settings changes write this user's real login items.
    autostart: bool,
    window: Option<AnyWindowHandle>,
    view: Option<WeakEntity<DeckardView>>,
    _tray: Option<Tray>,
    guard: Option<Guard>,
    /// The scheduler is stopping, to start again with a changed destination.
    restarting: bool,
    /// How many times a scheduler has started, for tests.
    pub starts: u32,
    /// Running as a demo; its folder is deleted on quit.
    pub demo: Option<Demo>,
    demo_folder: Option<demo::Folder>,
    /// The sample demo's made-up background scans have started.
    demo_scans_started: bool,
}

impl Global for AppState {}

impl AppState {
    /// State with no scheduler, tray or login items: for tests.
    #[cfg(test)]
    pub fn detached(paths: Paths, sources: Arc<dyn Sources>) -> Self {
        Self {
            paths,
            sources,
            secrets: Arc::new(deckard_core::secrets::MemorySecrets::default()),
            keychain: "a test keychain".into(),
            keychain_warning: None,
            notices: None,
            scheduler: None,
            scheduler_error: None,
            statuses: Vec::new(),
            autostart: false,
            window: None,
            view: None,
            _tray: None,
            guard: None,
            restarting: false,
            starts: 0,
            demo: None,
            demo_folder: None,
            demo_scans_started: false,
        }
    }
}

/// Start the scheduler if it isn't running.
fn ensure_scheduler(cx: &mut App) -> Result<(), String> {
    let s = cx.global::<AppState>();
    if s.scheduler.is_some() {
        return Ok(());
    }
    if s.restarting {
        return Err("Deckard is restarting its scans for the changed destination; try again in a moment.".into());
    }
    if s.demo == Some(Demo::Sample) {
        return Err("This is the sample demo: its sources are made up, so nothing scans. Run deckard --demo-real to scan this computer.".into());
    }
    let Some(notices) = s.notices.clone() else {
        return Err("Deckard's scheduler isn't running.".into());
    };
    let started = engine::start_scheduler(&s.paths, s.secrets.clone(), notices);
    let s = cx.global_mut::<AppState>();
    match started {
        Ok(scheduler) => {
            s.scheduler = Some(scheduler);
            s.starts += 1;
            s.scheduler_error = None;
            Ok(())
        }
        Err(e) => {
            eprintln!("[deckard] the scheduler could not start: {e}");
            s.scheduler_error = Some(e.clone());
            Err(e)
        }
    }
}

/// Stop the scheduler and start it again, for what it reads only at start: the
/// destination (and the schedule and `emit_scan_outcomes`), as the engine reads them only
/// when it starts. Running scans are told to stop, off the UI thread; the new scheduler
/// starts once they have. Nothing to do if none is running: the next start reads the file.
pub fn restart_scheduler(cx: &mut App) {
    let s = cx.global_mut::<AppState>();
    let Some(old) = s.scheduler.take() else { return };
    s.restarting = true;
    let stopped = cx.background_spawn(async move { old.shutdown() });
    cx.spawn(async move |cx| {
        stopped.await;
        cx.update(|cx| {
            cx.global_mut::<AppState>().restarting = false;
            if let Err(e) = ensure_scheduler(cx) {
                eprintln!("[deckard] the scheduler did not restart: {e}");
            }
            refresh_statuses(cx);
            with_view(cx, |v, _, cx| v.on_statuses(cx));
        });
    })
    .detach();
}

/// The sources the config holds, by id, with this computer's always among them.
pub fn configured_ids(cx: &App) -> HashSet<String> {
    let s = cx.global::<AppState>();
    let mut ids: HashSet<String> = s.statuses.iter().map(|x| x.key.source_id.clone()).collect();
    if let Ok(list) = s.sources.list() {
        ids.extend(list.iter().map(|d| engine::source_id(&d.vendor, &d.name)));
    }
    ids.insert(pipeline::source_id());
    ids
}

/// Scan one source now, or every source. Doesn't touch the view: callers inside it
/// notify it themselves.
pub fn scan(cx: &mut App, source_id: Option<&str>) -> Result<(), String> {
    ensure_scheduler(cx)?;
    let mut ids: Vec<String> = match source_id {
        Some(id) => vec![id.to_string()],
        None => configured_ids(cx).into_iter().collect(),
    };
    ids.sort();
    let s = cx.global::<AppState>();
    let scheduler = s.scheduler.as_ref().expect("started above");
    let errors: Vec<String> = ids.iter().filter_map(|id| scheduler.run_now(id, None).err().map(|e| e.0)).collect();
    refresh_statuses(cx);
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

/// Have the scheduler read the config again now, after the Sources screen changed it.
pub fn reload_config(cx: &mut App) -> Result<(), String> {
    match &cx.global::<AppState>().scheduler {
        Some(s) => s.reload_now().map_err(|e| e.0),
        None => Ok(()),
    }
}

fn refresh_statuses(cx: &mut App) {
    let statuses = cx.global::<AppState>().scheduler.as_ref().map(Scheduler::statuses);
    if let Some(statuses) = statuses {
        cx.global_mut::<AppState>().statuses = statuses;
    }
}

/// Save the settings and apply what they change outside the app.
pub fn apply_settings(new: &Settings, cx: &mut App) -> Result<(), String> {
    let s = cx.global::<AppState>();
    s.paths.save_settings(new).map_err(|e| format!("Couldn't save the settings: {e}"))?;
    if s.autostart {
        crate::login::apply_for_user(new.launch_at_login && new.keep_in_background)
            .map_err(|e| format!("Couldn't change launch at login: {e}"))?;
    }
    Ok(())
}

/// Run `f` on the open window's view, if there is one.
fn with_view<R>(cx: &mut App, f: impl FnOnce(&mut DeckardView, &mut Window, &mut Context<DeckardView>) -> R) -> Option<R> {
    let s = cx.global::<AppState>();
    let handle = s.window?;
    let view = s.view.as_ref()?.upgrade()?;
    handle.update(cx, |_, window, cx| view.update(cx, |v, cx| f(v, window, cx))).ok()
}

/// What the scheduler reported, on the main thread.
pub fn handle_notice(notice: Notice, cx: &mut App) {
    refresh_statuses(cx);
    match notice {
        Notice::ScanFinished(key, event) => scan_finished(key, event, cx),
        Notice::ConfigRejected(why) => {
            eprintln!("[deckard] config rejected: {why}");
            with_view(cx, |v, window, cx| {
                window.push_notification(Notification::error(why).title("Deckard couldn't use the changed sources"), cx);
                v.on_statuses(cx);
            });
        }
        // The engine needs restarting for these; the app restarts its scheduler. A notice
        // from a scheduler already replaced is passed over: the new one read the file.
        Notice::NeedsRestart(_) => {
            let changed = cx.global::<AppState>().scheduler.as_ref().map(Scheduler::restart_required).unwrap_or_default();
            if changed.is_empty() {
                return;
            }
            restart_scheduler(cx);
            with_view(cx, |v, window, cx| {
                let body = format!("Deckard restarted its scans to use the changed {}.", changed.join(", "));
                window.push_notification(Notification::info(body).title("Config applied"), cx);
                v.on_statuses(cx);
            });
        }
        Notice::ConfigApplied | Notice::ScanStarted(_) => {
            with_view(cx, |v, _, cx| v.on_statuses(cx));
        }
    }
}

/// Tell the user what a finished scan found: one OS notification at most, and a line in
/// the window.
fn scan_finished(key: ScanKey, event: deckard_core::Event, cx: &mut App) {
    let paths = cx.global::<AppState>().paths.clone();
    let read = || -> anyhow::Result<(Option<ScanNews>, Option<LocalScanRecord>)> {
        let store = Store::open(&paths.database())?;
        let news = store.scan_news(&event)?;
        let local = if key.source_id == pipeline::source_id() { store.last_local_scan()? } else { None };
        Ok((news, local))
    };
    let (news, local) = match read() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[deckard] could not read the scan's news: {e:#}");
            (None, None)
        }
    };
    let Some(news) = news else {
        with_view(cx, |v, _, cx| v.reload(cx));
        return;
    };
    let decision = notify::decide(&news, local.as_ref(), &paths.settings());
    eprintln!(
        "[deckard] scan of {} finished: ok={} baseline={} new={} alerts={}",
        notify::source_label(&news),
        news.succeeded,
        news.baseline,
        news.new_agents.len(),
        decision.alerts.len()
    );
    for alert in decision.alerts {
        cx.show_system_notification(SystemNotification {
            tag: alert.tag.into(),
            title: alert.title.into(),
            body: alert.body.into(),
            actions: vec![],
        });
    }
    with_view(cx, |v, window, cx| v.on_scan_finished(&key, &news, decision.summary, window, cx));
}

// ---------------------------------------------------------------- the view

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Permissions,
    /// The first run's scan: progress, then the list, or what went wrong.
    FirstScan,
    /// After the first scan: connect more sources now, or go to the dashboard.
    ConnectAsk,
    /// Connecting other sources, still in the first run.
    Connect,
    Main,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Inbox,
    Agents,
    Mcp,
    Sources,
    Settings,
}

pub struct DeckardView {
    paths: Paths,
    store: Result<Store, String>,
    pub(crate) screen: Screen,
    pub(crate) tab: Page,
    pub(crate) overview: Option<Overview>,
    pub(crate) last_local: Option<LocalScanRecord>,
    pub(crate) table: Entity<TableState<AgentsTable>>,
    pub(crate) selected: Option<(String, String)>,
    /// What the Inbox shows, and what has been marked done.
    pub(crate) inbox: inbox::State,
    /// The MCP tab: its filter, its search, and the server open in a dialog.
    pub(crate) mcp: mcp::State,
    pub(crate) mcp_search: Entity<InputState>,
    /// The page below the header, which scrolls as one.
    pub(crate) page_scroll: ScrollHandle,
    pub(crate) sources: Entity<SourcesPanel>,
    pub(crate) destination: Entity<DestinationPanel>,
    pub(crate) settings: Settings,
    /// When the earliest scan still running started.
    pub(crate) scanning: Option<DateTime<Utc>>,
    /// Why the first run's scan failed, until it's tried again.
    pub(crate) scan_error: Option<String>,
    /// The list's search box and its kind and source filters.
    pub(crate) search: Entity<InputState>,
    pub(crate) kind_filter: Entity<SelectState<Vec<String>>>,
    pub(crate) source_filter: Entity<SelectState<Vec<String>>>,
    /// What the two filters offer now: kinds, and sources as (id, label).
    filter_choices: (Vec<String>, Vec<(String, String)>),
    /// Whether the agent dialog shows the raw JSON.
    pub(crate) json_open: bool,
    /// The Govern dialog, when open.
    pub(crate) govern: Option<govern::Govern>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DeckardView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let paths = cx.global::<AppState>().paths.clone();
        let store = Store::open(&paths.database()).map_err(|e| e.to_string());
        let weak = cx.weak_entity();
        let table = cx.new(|cx| {
            let mut t = AgentsTable::default();
            t.view = Some(weak);
            TableState::new(t, window, cx)
        });
        let sources = cx.new(|cx| SourcesPanel::new(window, cx));
        let destination = cx.new(|cx| DestinationPanel::new(window, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search name, path, host, ID…"));
        let mcp_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search server, command, URL, host…"));
        let kind_filter = cx.new(|cx| SelectState::new(vec![EVERY_KIND.to_string()], Some(IndexPath::new(0)), window, cx));
        let source_filter = cx.new(|cx| SelectState::new(vec![EVERY_SOURCE.to_string()], Some(IndexPath::new(0)), window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&table, window, |this, table, event: &TableEvent, _, cx| {
                if let TableEvent::SelectRow(ix) = event {
                    this.selected = table.read(cx).delegate().key_at(*ix);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&search, window, |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    this.change_filter(|f| f.query = query, cx);
                }
            }),
            cx.subscribe_in(&kind_filter, window, |this, _, event: &SelectEvent<Vec<String>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                let kind = value.clone().filter(|v| v != EVERY_KIND);
                this.change_filter(|f| f.kind = kind, cx);
            }),
            cx.subscribe_in(&source_filter, window, |this, _, event: &SelectEvent<Vec<String>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                let id = value
                    .as_ref()
                    .and_then(|label| this.filter_choices.1.iter().find(|(_, l)| l == label))
                    .map(|(id, _)| id.clone());
                this.change_filter(|f| f.source = id, cx);
            }),
            cx.subscribe_in(&mcp_search, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            theme::follow_appearance(window, cx),
        ];
        let settings = paths.settings();
        let screen = if settings.onboarded { Screen::Main } else { Screen::Welcome };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            paths,
            store,
            screen,
            tab: Page::Agents,
            overview: None,
            last_local: None,
            table,
            selected: None,
            inbox: inbox::State::default(),
            mcp: mcp::State::default(),
            mcp_search,
            page_scroll: ScrollHandle::new(),
            sources,
            destination,
            settings,
            scanning: None,
            scan_error: None,
            search,
            kind_filter,
            source_filter,
            filter_choices: (Vec::new(), Vec::new()),
            json_open: false,
            govern: None,
            focus,
            _subscriptions: subscriptions,
        };
        this.load_done();
        this.reload(cx);
        this.on_statuses(cx);
        this
    }

    /// Re-read the inventory into the view: the sources the config still holds.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let Ok(store) = &self.store else { return };
        let now = Utc::now();
        let last_local = store.last_local_scan().ok().flatten();
        match store.overview(now) {
            Ok(mut o) => {
                o.retain_sources(&configured_ids(cx));
                if self.selected.as_ref().is_some_and(|k| !o.agents.iter().any(|a| &a.key() == k)) {
                    self.selected = None;
                }
                self.sources.update(cx, |p, cx| p.set_overview(&o, cx));
                let rows = AgentsTable::rows(&o);
                self.table.update(cx, |t, cx| {
                    t.delegate_mut().set_rows(rows);
                    t.refresh(cx);
                });
                self.overview = Some(o);
            }
            Err(e) => self.store = Err(e.to_string()),
        }
        self.last_local = last_local;
        cx.notify();
    }

    /// The scheduler's statuses changed.
    pub(crate) fn on_statuses(&mut self, cx: &mut Context<Self>) {
        let running = cx
            .global::<AppState>()
            .statuses
            .iter()
            .filter_map(|s| match s.state {
                ScanState::Running { started_at } => Some(started_at),
                _ => None,
            })
            .min();
        let was = self.scanning;
        self.scanning = running;
        if was.is_none() && running.is_some() {
            // Count the seconds up while it runs.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let running = this.update(cx, |view, cx| {
                        cx.notify();
                        view.scanning.is_some()
                    });
                    if !matches!(running, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        self.sources.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn on_scan_finished(
        &mut self,
        key: &ScanKey,
        news: &ScanNews,
        summary: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_statuses(cx);
        self.reload(cx);
        if self.screen == Screen::FirstScan && key.source_id == pipeline::source_id() {
            if news.succeeded {
                self.settings.onboarded = true;
                if let Err(e) = self.paths.save_settings(&self.settings) {
                    eprintln!("[deckard] could not save settings: {e}");
                }
                self.go(Screen::ConnectAsk, window, cx);
            } else {
                // The first run stays on the scan screen with the reason and a way to try again.
                self.scan_error = Some(news.error.clone().unwrap_or_else(|| "The scan failed.".into()));
            }
        }
        if let Some(summary) = summary {
            if self.screen == Screen::Main {
                let n = if news.succeeded { Notification::info(summary) } else { Notification::warning(summary) };
                window.push_notification(n, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = screen;
        if screen == Screen::FirstScan {
            self.start_first_scan(cx);
        }
        if matches!(screen, Screen::Connect | Screen::Main) {
            self.sources.update(cx, |p, cx| p.refresh(cx));
        }
        if screen == Screen::Main {
            self.reload(cx);
        }
        if screen == Screen::Main && self.tab == Page::Agents {
            let focus = self.table.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn set_tab(&mut self, tab: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Page::Sources {
            self.sources.update(cx, |p, cx| p.refresh(cx));
        }
        if tab == Page::Agents {
            self.reload(cx);
            let focus = self.table.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The first run's scan of this computer, through the scheduler like every other.
    pub(crate) fn start_first_scan(&mut self, cx: &mut Context<Self>) {
        self.scan_error = None;
        if let Err(e) = scan(cx, Some(&pipeline::source_id())) {
            self.scan_error = Some(e);
        }
        self.on_statuses(cx);
    }

    pub(crate) fn scan_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = scan(cx, None) {
            window.push_notification(Notification::error(e).title("Deckard couldn't start the scans"), cx);
        }
        self.on_statuses(cx);
    }

    /// Change the list's search or filters, and show what they leave.
    pub(crate) fn change_filter(&mut self, change: impl FnOnce(&mut agents::Filter), cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            let mut f = t.delegate().filter.clone();
            change(&mut f);
            t.delegate_mut().set_filter(f);
            t.clear_selection(cx);
            t.refresh(cx);
        });
        cx.notify();
    }

    pub(crate) fn set_status_filter(&mut self, status: agents::StatusFilter, cx: &mut Context<Self>) {
        self.change_filter(|f| f.status = status, cx);
    }

    /// Offer the kinds and sources the inventory has now, keeping what's chosen if it's
    /// still there.
    pub(crate) fn sync_filter_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = &self.overview else { return };
        let mut kinds: Vec<String> = o.agents.iter().filter_map(|a| a.facts().kind).collect();
        kinds.sort();
        kinds.dedup();
        let mut sources: Vec<(String, String)> =
            o.agents.iter().map(|a| (a.source.id.clone(), a.source.name.clone().unwrap_or_else(|| a.source.id.clone()))).collect();
        sources.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        sources.dedup();
        if (&kinds, &sources) == (&self.filter_choices.0, &self.filter_choices.1) {
            return;
        }
        let filter = self.table.read(cx).delegate().filter.clone();
        let kind = filter.kind.filter(|k| kinds.contains(k));
        let source = filter.source.filter(|s| sources.iter().any(|(id, _)| id == s));
        let kind_items: Vec<String> = std::iter::once(EVERY_KIND.to_string()).chain(kinds.iter().cloned()).collect();
        let kind_ix = kind.as_ref().and_then(|k| kinds.iter().position(|x| x == k)).map_or(0, |i| i + 1);
        let source_items: Vec<String> = std::iter::once(EVERY_SOURCE.to_string()).chain(sources.iter().map(|(_, l)| l.clone())).collect();
        let source_ix = source.as_ref().and_then(|s| sources.iter().position(|(id, _)| id == s)).map_or(0, |i| i + 1);
        self.kind_filter.update(cx, |s, cx| {
            s.set_items(kind_items, window, cx);
            s.set_selected_index(Some(IndexPath::new(kind_ix)), window, cx);
        });
        self.source_filter.update(cx, |s, cx| {
            s.set_items(source_items, window, cx);
            s.set_selected_index(Some(IndexPath::new(source_ix)), window, cx);
        });
        self.filter_choices = (kinds, sources);
        self.change_filter(|f| (f.kind, f.source) = (kind, source), cx);
    }

    /// Show one agent in the drawer.
    pub(crate) fn open_agent(&mut self, key: (String, String), _window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.table.read(cx).delegate().index_of(&key);
        self.selected = Some(key);
        if let Some(ix) = ix {
            self.table.update(cx, |t, cx| t.set_selected_row(ix, cx));
        }
        cx.notify();
    }

    pub(crate) fn open_govern(&mut self, g: govern::Govern, cx: &mut Context<Self>) {
        self.govern = Some(g);
        cx.notify();
    }

    pub(crate) fn close_govern(&mut self, cx: &mut Context<Self>) {
        self.govern = None;
        cx.notify();
    }

    pub(crate) fn close_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        self.table.update(cx, |t, cx| t.clear_selection(cx));
        let focus = self.table.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Open what a clicked notification points at.
    pub(crate) fn show_click(&mut self, click: &Click, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen != Screen::Main {
            return;
        }
        match click {
            Click::Agent { source_id, external_id } => {
                self.set_tab(Page::Agents, window, cx);
                self.open_agent((source_id.clone(), external_id.clone()), window, cx);
            }
            Click::McpServer { source_id, external_id } => {
                self.open_mcp((source_id.clone(), external_id.clone()), window, cx);
            }
            Click::Source { source_id } => {
                self.set_tab(Page::Sources, window, cx);
                self.sources.update(cx, |p, cx| p.highlight(source_id, cx));
            }
        }
        cx.notify();
    }

    pub(crate) fn change_settings(&mut self, change: impl FnOnce(&mut Settings), window: &mut Window, cx: &mut Context<Self>) {
        let mut new = self.settings.clone();
        change(&mut new);
        match apply_settings(&new, cx) {
            Ok(()) => self.settings = new,
            Err(e) => window.push_notification(Notification::error(e), cx),
        }
        cx.notify();
    }

    /// Ctrl+1/2/3 (Cmd on macOS) switch pages, whatever has focus.
    fn on_shortcut(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Esc closes the topmost dialog: Govern, the source's, then the agent's, whatever has
        // focus under it.
        if event.keystroke.key == "escape" && self.govern.is_some() {
            self.close_govern(cx);
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "escape" && self.sources.read(cx).editor.is_some() {
            self.sources.update(cx, |p, cx| p.cancel(cx));
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "escape" && self.screen == Screen::Main && self.tab == Page::Mcp && self.mcp.selected.is_some() {
            self.close_mcp(cx);
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "escape" && self.screen == Screen::Main && self.tab == Page::Agents && self.selected.is_some() {
            self.close_agent(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.screen == Screen::Main && event.keystroke.modifiers.secondary(cx) {
            let page = match event.keystroke.key.as_str() {
                "1" => Some(Page::Inbox),
                "2" => Some(Page::Agents),
                "3" => Some(Page::Mcp),
                "4" => Some(Page::Sources),
                "5" => Some(Page::Settings),
                // Ctrl+N: add a source.
                "n" => {
                    self.set_tab(Page::Sources, window, cx);
                    self.sources.update(cx, |p, cx| p.start_add_any(window, cx));
                    cx.stop_propagation();
                    None
                }
                _ => None,
            };
            if let Some(page) = page {
                self.set_tab(page, window, cx);
                cx.stop_propagation();
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The first run's steps answer Enter, so they can be gone through from the keyboard.
        if event.keystroke.key != "enter" {
            return;
        }
        match self.screen {
            Screen::Welcome => self.go(Screen::Permissions, window, cx),
            Screen::Permissions => self.go(Screen::FirstScan, window, cx),
            Screen::FirstScan if self.scanning.is_none() && self.scan_error.is_some() => self.start_first_scan(cx),
            Screen::ConnectAsk => self.go(Screen::Connect, window, cx),
            // Enter in the source dialog saves it; on the page it moves on.
            Screen::Connect if self.sources.read(cx).editor.is_none() => self.go(Screen::Main, window, cx),
            _ => {}
        }
    }

    /// The viewer's call to action, above everything.
    fn cta_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        h_flex()
            .id("cta-bar")
            .justify_center()
            .flex_wrap()
            .gap_1()
            .px_6()
            .py(px(8.))
            .items_center()
            .gap_3()
            .bg(p.accent_soft)
            .border_b_1()
            .border_color(cx.theme().border)
            .text_color(cx.theme().foreground)
            .text_size(px(13.))
            .child("Found agents you didn't expect? Arthur is how you govern them, with enforced policy and automated response.")
            .child(
                div()
                    .id("cta-link")
                    .px(px(12.))
                    .py(px(4.))
                    .rounded(px(8.))
                    .bg(cx.theme().primary)
                    .text_color(cx.theme().primary_foreground)
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .child("Talk to the Arthur Team")
                    .on_click(|_, _, cx| cx.open_url(CTA_URL)),
            )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scanning = self.scanning;
        let now = Utc::now();
        let status = match (scanning, &self.last_local) {
            (Some(s), _) => format!("Scanning… {} s", (now - s).num_seconds().max(0)),
            (None, Some(l)) if l.error.is_some() => format!("Last scan {} failed", fmt::ago(l.finished_at, now)),
            (None, Some(l)) => format!("Updated {}", fmt::ago(l.finished_at, now)),
            (None, None) => "Not scanned yet".into(),
        };
        let exact = self.last_local.as_ref().map(|l| {
            let mut parts = vec![fmt::exact(l.finished_at)];
            let d = (l.finished_at - l.started_at).to_std().unwrap_or_default();
            parts.push(format!("took {}", fmt::duration(d)));
            if let Some(n) = l.rows {
                parts.push(format!("{n} items read"));
            }
            if l.error.is_none() {
                parts.push(if l.blind_spots.is_empty() { "no blind spots".into() } else { format!("{} blind spots", l.blind_spots.len()) });
            }
            parts.join(" · ")
        });
        v_flex()
            .child(
                h_flex()
                    .px_6()
                    .py(px(14.))
                    .gap_3()
                    .items_center()
                    .bg(theme::palette(cx).surface)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(theme::owl(px(31.)))
                    .child(
                        v_flex()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(theme::heading("Deckard", 30.))
                                    .children(cx.global::<AppState>().demo.map(|d| {
                                        let (label, tip) = match d {
                                            Demo::Real => ("Demo", "A throwaway folder: everything here goes when Deckard quits."),
                                            Demo::Sample => ("Sample data", "Made-up agents and sources. Nothing is scanned, and it all goes when Deckard quits."),
                                        };
                                        div()
                                            .id("demo-badge")
                                            .child(theme::badge(label, theme::Tone::Warn, cx))
                                            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child("AI agents found across your sources"),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("scan-progress")
                            .text_size(px(12.5))
                            .text_color(cx.theme().muted_foreground)
                            .child(status)
                            .when_some(exact, |d, t| d.tooltip(move |window, cx| Tooltip::new(t.clone()).build(window, cx))),
                    )
                    .child(
                        Button::new("scan-now")
                            .outline()
                            .icon(IconName::RefreshCw)
                            .tooltip("Scan every source now")
                            .label(if scanning.is_some() { "Refreshing…" } else { "Refresh" })
                            .loading(scanning.is_some())
                            .disabled(scanning.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.scan_all(window, cx))),
                    ),
            )
            .children(cx.global::<AppState>().scheduler_error.clone().map(|e| {
                let p = theme::palette(cx);
                div()
                    .id("scheduler-error")
                    .mx_6()
                    .mt_4()
                    .px(px(14.))
                    .py_3()
                    .rounded(px(10.))
                    .bg(p.bad_soft)
                    .text_color(p.bad)
                    .border_1()
                    .border_color(p.bad.opacity(0.3))
                    .text_sm()
                    .child(format!("Deckard can't scan on a schedule: {e}"))
            }))
    }

    /// Inbox, Agents, MCP Servers, Sources and Settings, as underlined tabs.
    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.overview.as_ref().map_or(0, |o| o.agents.iter().filter(|a| a.is_current()).count());
        let sources = configured_ids(cx).len();
        let open = self.inbox_open();
        let mcp_count = self.overview.as_ref().map_or(0, |o| o.mcp_servers.iter().filter(|m| m.is_current()).count());
        let tab = |id: &'static str, label: &'static str, count: Option<usize>, page: Page, cx: &mut Context<Self>| {
            let on = self.tab == page;
            h_flex()
                .id(id)
                .gap(px(5.))
                .px_3()
                .py_2()
                .mb(px(-1.))
                .border_b_2()
                .border_color(if on { cx.theme().primary } else { transparent_black() })
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { cx.theme().foreground } else { cx.theme().muted_foreground })
                .hover(|s| s.text_color(cx.theme().foreground))
                .child(label)
                .children(count.map(|n| {
                    div().font_weight(FontWeight::NORMAL).text_color(cx.theme().muted_foreground).child(n.to_string())
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(page, window, cx)))
        };
        h_flex()
            .id("main-tabs")
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(tab("tab-inbox", "Inbox", None, Page::Inbox, cx).when(open > 0, |t| {
                t.child(
                    div()
                        .id("inbox-count")
                        .px(px(7.))
                        .rounded_full()
                        .bg(cx.theme().primary)
                        .text_color(cx.theme().primary_foreground)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(open.to_string()),
                )
            }))
            .child(tab("tab-agents", "Agents", Some(agents), Page::Agents, cx))
            .child(tab("tab-mcp", "MCP Servers", Some(mcp_count), Page::Mcp, cx))
            .child(tab("tab-sources", "Sources", Some(sources), Page::Sources, cx))
            .child(tab("tab-settings", "Settings", None, Page::Settings, cx))
    }

    fn main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Page::Inbox => inbox::view(self, cx).into_any_element(),
            Page::Agents => agents::view(self, window, cx).into_any_element(),
            Page::Mcp => mcp::view(self, cx).into_any_element(),
            Page::Sources => div().w_full().child(self.sources.clone()).into_any_element(),
            Page::Settings => settings::view(self, cx).into_any_element(),
        };
        let column = v_flex()
            .w_full()
            .max_w(px(1280.))
            .px_6()
            .pt_5()
            .pb_6()
            .gap_4()
            .child(self.tabs(cx))
            .child(body);
        // The whole page scrolls under the header, and the list is as tall as its rows, so
        // one scroll moves everything (a list scrolling inside a scrolling page would move
        // both at once).
        v_flex()
            .size_full()
            .child(self.cta_bar(cx))
            .child(self.header(cx))
            .child(
                v_flex()
                    .id("page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.page_scroll)
                    .vertical_scrollbar(&self.page_scroll)
                    .child(h_flex().flex_none().w_full().justify_center().child(column)),
            )
    }
}

impl Render for DeckardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.store, self.screen) {
            (Err(e), _) => onboarding::problem(
                "Deckard can't open its inventory",
                format!("{e}\n\nIt keeps it at {}.", self.paths.database().display()),
                cx,
            )
            .into_any_element(),
            (Ok(_), Screen::Welcome) => onboarding::welcome(cx).into_any_element(),
            (Ok(_), Screen::Permissions) => onboarding::permissions(cx).into_any_element(),
            (Ok(_), Screen::FirstScan) => onboarding::first_scan(self, cx).into_any_element(),
            (Ok(_), Screen::ConnectAsk) => onboarding::connect_ask(self, cx).into_any_element(),
            (Ok(_), Screen::Connect) => onboarding::connect(self, cx).into_any_element(),
            (Ok(_), Screen::Main) => self.main(window, cx).into_any_element(),
        };
        div()
            .id("deckard")
            .key_context("Deckard")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_shortcut(e, window, cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_key(e, window, cx)))
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(body)
            .when(self.screen == Screen::Main && self.tab == Page::Agents, |d| d.children(agents::drawer(self, cx)))
            .when(self.screen == Screen::Main && self.tab == Page::Mcp, |d| d.children(mcp::dialog(self, cx)))
            .when(matches!(self.screen, Screen::Main | Screen::Connect), |d| {
                d.children(self.sources.update(cx, |p, cx| p.dialog(cx)))
            })
            .when(self.screen == Screen::Main, |d| d.children(inbox::toast(self, cx)))
            .children(self.govern.clone().map(|g| govern::dialog(&g, cx)))
    }
}

// ---------------------------------------------------------------- the window

fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1240.), px(800.)), cx)),
        titlebar: Some(TitlebarOptions { title: Some("Deckard".into()), ..Default::default() }),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    }
}

/// Show the window: bring the open one forward, or open one.
fn open_window(cx: &mut App) {
    if let Some(handle) = cx.global::<AppState>().window {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    match gpui_kit::open_window(window_options(cx), cx, |window, cx| cx.new(|cx| DeckardView::new(window, cx))) {
        Ok((handle, view)) => {
            let s = cx.global_mut::<AppState>();
            s.window = Some(handle);
            s.view = Some(view.downgrade());
            cx.activate(true);
        }
        Err(e) => eprintln!("[deckard] could not open a window: {e:#}"),
    }
}

/// Show the window, connecting to the display first when the app is headless.
async fn open(activation_token: Option<String>, cx: &mut AsyncApp) {
    #[cfg(target_os = "linux")]
    {
        if cx.update(|cx| cx.graphical_environment().is_none()) {
            let mut env = GraphicalEnvironment::detect();
            env.activation_token = activation_token;
            let switch = cx.update(|cx| cx.request_windowing(WindowingRequest::Windowed(env)));
            if let Err(e) = switch.await {
                eprintln!("[deckard] could not connect to the display: {e:#}");
                return;
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = activation_token;
    cx.update(open_window);
}

/// The window closed: keep scanning in the background, or quit, as the user chose.
fn window_closed(cx: &mut App) {
    if !cx.windows().is_empty() {
        return;
    }
    let s = cx.global_mut::<AppState>();
    s.window = None;
    s.view = None;
    if !s.paths.settings().keep_in_background {
        quit(cx);
        return;
    }
    start_demo_scans(cx);
    #[cfg(target_os = "linux")]
    if cx.graphical_environment().is_some() {
        let switch = cx.request_windowing(WindowingRequest::Headless);
        cx.spawn(async move |_| {
            if let Err(e) = switch.await {
                eprintln!("[deckard] could not let go of the display: {e:#}");
            }
        })
        .detach();
    }
}

/// In the sample demo, the first time the window closes: run its made-up background scans
/// of this computer, [`demo::SCAN_GAP`] apart, each reported as a real scan would be.
fn start_demo_scans(cx: &mut App) {
    let s = cx.global_mut::<AppState>();
    if s.demo != Some(Demo::Sample) || s.demo_scans_started {
        return;
    }
    s.demo_scans_started = true;
    let paths = s.paths.clone();
    eprintln!("[deckard] demo: {} made-up background scans, {}s apart", demo::BACKGROUND_SCANS, demo::SCAN_GAP.as_secs());
    cx.spawn(async move |cx| {
        for step in 0..demo::BACKGROUND_SCANS {
            cx.background_executor().timer(demo::SCAN_GAP).await;
            match demo::background_scan(&paths, step, chrono::Utc::now()) {
                Ok((key, outcome)) => cx.update(|cx| scan_finished(key, outcome, cx)),
                Err(e) => eprintln!("[deckard] the demo's background scan failed: {e:#}"),
            }
        }
    })
    .detach();
}

fn quit(cx: &mut App) {
    let s = cx.global_mut::<AppState>();
    let scheduler = s.scheduler.take();
    let guard = s.guard.take();
    s._tray = None;
    let folder = s.demo_folder.take();
    if let Some(scheduler) = scheduler {
        scheduler.shutdown();
    }
    drop(guard);
    if let Some(mut folder) = folder {
        folder.remove();
    }
    cx.quit();
}

async fn serve(rx: Receiver<Cmd>, cx: &mut AsyncApp) {
    while let Ok(cmd) = rx.recv().await {
        match cmd {
            Cmd::Open { activation_token } => open(activation_token, cx).await,
            Cmd::ScanAll => cx.update(|cx| {
                if let Err(e) = scan(cx, None) {
                    eprintln!("[deckard] scan now: {e}");
                }
                with_view(cx, |v, _, cx| v.on_statuses(cx));
            }),
            Cmd::Quit => {
                cx.update(quit);
                break;
            }
            Cmd::Notice(notice) => cx.update(|cx| handle_notice(notice, cx)),
            Cmd::Clicked(tag) => {
                eprintln!("[deckard] notification clicked: {tag}");
                open(None, cx).await;
                if let Some(click) = Click::parse(&tag) {
                    cx.update(|cx| with_view(cx, |v, window, cx| v.show_click(&click, window, cx)));
                }
            }
        }
    }
}

pub fn run(launch: Launch) {
    let Launch { paths, mut guard, keychain, background, demo } = launch;
    let (demo, demo_folder) = match demo {
        Some((d, f)) => (Some(d), Some(f)),
        None => (None, None),
    };
    let (tx, rx) = smol::channel::unbounded();

    let open_tx = tx.clone();
    if let Err(e) = guard.serve(move |crate::instance::Request::Open { activation_token }| {
        let _ = open_tx.send_blocking(Cmd::Open { activation_token });
    }) {
        eprintln!("[deckard] other launches can't reach this one: {e}");
    }

    // The scheduler's notices come from its own threads, on a std channel.
    let (notices, notices_rx) = std::sync::mpsc::channel::<Notice>();
    let notice_tx = tx.clone();
    std::thread::Builder::new()
        .name("notices".into())
        .spawn(move || {
            while let Ok(n) = notices_rx.recv() {
                if notice_tx.send_blocking(Cmd::Notice(n)).is_err() {
                    break;
                }
            }
        })
        .expect("a thread");

    #[cfg(target_os = "linux")]
    let app = {
        let app = gpui_kit::platform::linux(WindowingModes::all());
        if background { app.with_windowing(WindowingRequest::Headless) } else { app }
    };
    #[cfg(not(target_os = "linux"))]
    let app = gpui_kit::application();

    app.with_assets(gpui_kit::assets::Assets)
        // Keep running with no window open: the tray and other launches bring one back.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::install(cx);
            cx.set_app_identity(APP_ID, "Deckard");
            cx.on_window_closed(|cx, _| window_closed(cx)).detach();
            let click_tx = tx.clone();
            // Replaces gpui-component's own handler: this app routes clicks itself.
            cx.on_system_notification_response(move |response, _| {
                let _ = click_tx.try_send(Cmd::Clicked(response.tag.to_string()));
            });
            let settings = paths.settings();
            cx.set_global(AppState {
                paths: paths.clone(),
                sources: Arc::new(engine::Core { config: paths.config(), secrets: keychain.store.clone() }),
                secrets: keychain.store.clone(),
                keychain: keychain.description.clone(),
                keychain_warning: keychain.warning.clone(),
                notices: Some(notices),
                scheduler: None,
                scheduler_error: None,
                statuses: Vec::new(),
                // A demo never writes this user's login items.
                autostart: demo.is_none(),
                window: None,
                view: None,
                _tray: Some(Tray::show(tx.clone())),
                guard: Some(guard),
                restarting: false,
                starts: 0,
                demo,
                demo_folder,
                demo_scans_started: false,
            });
            if demo.is_none() {
                if let Err(e) = crate::login::apply_for_user(settings.launch_at_login && settings.keep_in_background) {
                    eprintln!("[deckard] launch at login: {e}");
                }
            }
            if demo == Some(Demo::Sample) {
                cx.global_mut::<AppState>().statuses = demo::statuses(chrono::Utc::now());
            } else if settings.onboarded {
                // Until the first run is done, the first scan starts the scheduler.
                let _ = ensure_scheduler(cx);
                refresh_statuses(cx);
            }
            if !background || !settings.onboarded {
                open_window(cx);
            }
            cx.spawn(async move |cx| serve(rx, cx).await).detach();
        });
}

// ---------------------------------------------------------------- interaction tests
//
// Real input through GPUI Kit's headless test windows: keys are dispatched as platform
// events to whatever has focus, as on a desktop.

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    // `use gpui_kit::*` glob-imports GPUI's `test` attribute macro, which shadows the
    // built-in `#[test]` that `#[gpui_kit::test]` expands to.
    use ::core::prelude::v1::test;
    use deckard_core::Sink as _;
    use gpui_kit::test::TestWindowExt as _;

    pub(crate) fn open_with(
        paths: Paths,
        sources: Arc<dyn Sources>,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<DeckardView>) {
        open_sized(paths, sources, size(px(1240.), px(800.)), cx)
    }

    fn open_sized(
        paths: Paths,
        sources: Arc<dyn Sources>,
        window_size: gpui_kit::Size<Pixels>,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<DeckardView>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::install(cx);
            cx.set_app_identity(APP_ID, "Deckard");
            cx.set_global(AppState::detached(paths, sources));
            let bounds = Bounds { origin: Point::default(), size: window_size };
            let (handle, view) = gpui_kit::open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                cx,
                move |window, cx| cx.new(|cx| DeckardView::new(window, cx)),
            )
            .expect("test window");
            let s = cx.global_mut::<AppState>();
            s.window = Some(handle);
            s.view = Some(view.downgrade());
            (handle, view)
        })
    }

    fn open(paths: Paths, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<DeckardView>) {
        open_with(paths, Arc::new(sources::tests::FakeSources::default()), cx)
    }

    fn onboarded(dir: &std::path::Path) -> Paths {
        let paths = Paths::at(dir);
        paths.save_settings(&Settings { onboarded: true, ..Default::default() }).unwrap();
        paths
    }

    fn fixture() -> Vec<serde_json::Value> {
        serde_json::from_str(include_str!("../../../store/tests/fixtures/engine-local-scan.json")).unwrap()
    }

    #[gpui_kit::test]
    fn a_first_run_starts_with_the_welcome_and_enter_moves_on(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (window, view) = open(Paths::at(dir.path()), cx);
        cx.update(|cx| assert_eq!(view.read(cx).screen, Screen::Welcome));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert_eq!(view.read(cx).screen, Screen::Permissions));
        // Enter again starts the first scan, through the scheduler; with none here, the
        // scan screen says why instead of hanging.
        cx.update_window(window, |_, window, cx| {
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.screen, Screen::FirstScan);
            assert!(v.scan_error.as_deref().unwrap_or("").contains("scheduler"), "{:?}", v.scan_error);
        });
    }

    #[gpui_kit::test]
    fn after_the_first_scan_enter_connects_sources_and_then_opens_the_dashboard(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (window, view) = open(Paths::at(dir.path()), cx);
        let screen = |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).screen);
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| v.go(Screen::ConnectAsk, window, cx));
            window.render_frame(cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(screen(cx), Screen::Connect);

        // A kind opens the add dialog over the page; Enter there doesn't leave the page,
        // and Esc closes the dialog.
        let sources = cx.update(|cx| view.read(cx).sources.clone());
        cx.update_window(window, |_, window, cx| {
            sources.update(cx, |p, cx| p.start_add("aws_bedrock", window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert!(sources.read(cx).editor.as_ref().is_some_and(|e| e.kind.is_some()), "adding offers the kind"));
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert!(sources.read(cx).editor.is_none()));
        assert_eq!(screen(cx), Screen::Connect);

        cx.update_window(window, |_, window, cx| {
            window.focus(&view.read(cx).focus.clone(), cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(screen(cx), Screen::Main);
    }

    #[gpui_kit::test]
    fn a_later_launch_opens_the_list_and_selecting_a_row_shows_that_agent(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        Store::open(&paths.database()).unwrap().publish(&fixture()).unwrap();

        let (window, view) = open(paths, cx);
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.screen, Screen::Main);
            assert_eq!(v.table.read(cx).delegate().names(), ["Claude Code", "Claude in Chrome"]);
            assert_eq!(v.selected, None, "no drawer until a row is picked");
        });
        let table = cx.update(|cx| view.read(cx).table.clone());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            table.update(cx, |t, cx| t.set_selected_row(1, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let k = view.read(cx).selected.clone().unwrap();
            assert!(k.1.ends_with(":claude-in-chrome"), "{k:?}");
        });
    }

    #[gpui_kit::test]
    fn govern_opens_over_the_agent_and_escape_closes_the_top_dialog_first(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        Store::open(&paths.database()).unwrap().publish(&fixture()).unwrap();
        let (window, view) = open(paths, cx);
        let key = cx.update(|cx| view.read(cx).table.read(cx).delegate().key_at(0).unwrap());
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.open_agent(key.clone(), window, cx);
                v.open_govern(govern::Govern::agent("Claude Code", "agent-detail"), cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let g = view.read(cx).govern.clone().unwrap();
            assert!(g.url().ends_with("utm_content=agent-detail"), "{}", g.url());
        });
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let v = view.read(cx);
            assert!(v.govern.is_none());
            assert!(v.selected.is_some(), "the agent stays open under Govern");
        });
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert!(view.read(cx).selected.is_none()));
    }

    /// The fixture scanned two days ago, then again now with one agent more: that one
    /// is new.
    fn two_scans_one_new() -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
        let at = |t: chrono::DateTime<Utc>, events: &mut Vec<serde_json::Value>| {
            for e in events.iter_mut() {
                e["observed_at"] = t.to_rfc3339().into();
                if e["event_type"] == "arthur.discovery.scan_outcome" {
                    e["outcome"]["started_at"] = t.to_rfc3339().into();
                    e["outcome"]["finished_at"] = t.to_rfc3339().into();
                }
            }
        };
        let mut before = fixture();
        at(Utc::now() - chrono::Duration::days(2), &mut before);
        let (mut now, _) = rescan_with_new_agent(&fixture());
        at(Utc::now(), &mut now);
        (before, now)
    }

    #[gpui_kit::test]
    fn new_agents_wait_in_the_inbox_until_marked_done_and_stay_done(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        let (before, now) = two_scans_one_new();
        let mut store = Store::open(&paths.database()).unwrap();
        store.publish(&before).unwrap();
        store.publish(&now).unwrap();
        drop(store);
        let (window, view) = open(paths.clone(), cx);
        let open_now = |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).inbox_open());
        assert_eq!(open_now(cx), 1, "the agent the second scan found is new");

        let first = cx.update(|cx| {
            let v = view.read(cx);
            inbox::items(v.overview.as_ref().unwrap(), v.last_local.as_ref())[0].id.clone()
        });
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.set_tab(Page::Inbox, window, cx);
                v.mark_done(vec![first.clone()], cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(open_now(cx), 0);
        cx.update(|cx| assert!(view.read(cx).inbox.undo.is_some(), "Undo is offered"));

        // Done outlives the window.
        drop(view);
        let (_, again) = open(paths, cx);
        cx.update(|cx| assert_eq!(again.read(cx).inbox_open(), 0));
        cx.update(|cx| again.update(cx, |v, cx| v.reopen(vec![first.clone()], cx)));
        cx.update(|cx| assert_eq!(again.read(cx).inbox_open(), 1));
    }

    #[gpui_kit::test]
    fn the_mcp_tab_lists_servers_and_a_new_one_reaches_the_inbox(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        let (before, mut now) = two_scans_one_new();
        let outcome = now.iter().find(|e| e["event_type"] == "arthur.discovery.scan_outcome").unwrap().clone();
        let mut server = outcome.clone();
        server["event_type"] = "arthur.discovery.mcp_server".into();
        server.as_object_mut().unwrap().remove("outcome");
        server["mcp_server"] = serde_json::json!({
            "external_id": "gh", "name": "github", "transport": "http",
            "url": "https://api.githubcopilot.com/mcp/", "auth": "none"
        });
        now.insert(0, server);
        let mut store = Store::open(&paths.database()).unwrap();
        store.publish(&before).unwrap();
        store.publish(&now).unwrap();
        drop(store);
        let (window, view) = open(paths, cx);
        let inbox = cx.update(|cx| {
            let v = view.read(cx);
            inbox::items(v.overview.as_ref().unwrap(), v.last_local.as_ref())
        });
        let mcp: Vec<&str> = inbox.iter().filter(|i| i.category == inbox::Category::Mcp).map(|i| i.label).collect();
        assert_eq!(mcp, ["No auth", "New MCP server"], "a remote server without auth is a warning, and it's new");

        let key = cx.update(|cx| view.read(cx).overview.as_ref().unwrap().mcp_servers[0].key());
        cx.update_window(window, |_, window, cx| {
            window.press("ctrl-3", cx);
            window.render_frame(cx);
            view.update(cx, |v, cx| v.open_mcp(key.clone(), window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.tab, Page::Mcp);
            assert_eq!(v.mcp.selected.as_ref(), Some(&key));
        });
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert!(view.read(cx).mcp.selected.is_none(), "Esc closes the server"));
    }

    #[gpui_kit::test]
    fn search_and_filters_narrow_the_list_and_escape_closes_the_drawer(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        Store::open(&paths.database()).unwrap().publish(&fixture()).unwrap();
        let (window, view) = open(paths, cx);
        let names = |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).table.read(cx).delegate().names());

        cx.update(|cx| view.update(cx, |v, cx| v.change_filter(|f| f.query = "CHROME".into(), cx)));
        assert_eq!(names(cx), ["Claude in Chrome"]);
        cx.update(|cx| view.update(cx, |v, cx| v.change_filter(|f| f.query.clear(), cx)));
        cx.update(|cx| view.update(cx, |v, cx| v.set_status_filter(agents::StatusFilter::Gone, cx)));
        assert!(names(cx).is_empty(), "nothing in the fixture is gone");
        cx.update(|cx| view.update(cx, |v, cx| v.set_status_filter(agents::StatusFilter::All, cx)));
        cx.update(|cx| view.update(cx, |v, cx| v.change_filter(|f| f.kind = Some("Browser agent".into()), cx)));
        assert_eq!(names(cx), ["Claude in Chrome"]);

        let table = cx.update(|cx| view.read(cx).table.clone());
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            table.update(cx, |t, cx| t.set_selected_row(0, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert!(view.read(cx).selected.as_ref().is_some_and(|k| k.1.ends_with(":claude-in-chrome"))));
        cx.update_window(window, |_, window, cx| {
            window.press("escape", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| assert_eq!(view.read(cx).selected, None, "Esc closes the drawer"));
    }

    #[gpui_kit::test]
    fn scrolling_over_the_list_scrolls_the_page_to_its_end(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        Store::open(&paths.database()).unwrap().publish(&fixture()).unwrap();
        // A short window, so the page is taller than it.
        let fake = Arc::new(sources::tests::FakeSources::default());
        let (window, view) = open_sized(paths, fake, size(px(1240.), px(300.)), cx);
        let page = cx.update(|cx| view.read(cx).page_scroll.clone());
        // Low in the window: the list, under the filters.
        let over_list = point(px(600.), px(290.));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..40 {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: over_list,
                        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                        ..Default::default()
                    }),
                    cx,
                );
                window.render_frame(cx);
            }
        })
        .unwrap();
        let (offset, max) = (page.offset().y, page.max_offset().y);
        assert!(max > px(50.), "the page is taller than the window: {max:?}");
        assert_eq!(offset, -max, "the swipe went on down the page over the list");
    }

    /// The fixture's scan, re-dated, with one agent the first scan didn't have.
    fn rescan_with_new_agent(first: &[serde_json::Value]) -> (Vec<serde_json::Value>, serde_json::Value) {
        let later = |e: &mut serde_json::Value, at: &str| {
            e["observed_at"] = at.into();
            if e["event_type"] == "arthur.discovery.scan_outcome" {
                e["outcome"]["started_at"] = "2030-01-01T00:00:00Z".into();
                e["outcome"]["finished_at"] = at.into();
            }
        };
        let mut events: Vec<serde_json::Value> = first.to_vec();
        for e in &mut events {
            later(e, "2030-01-01T00:00:10Z");
        }
        let template = events.iter().find(|e| e["event_type"] == "arthur.discovery.agent").unwrap().clone();
        let mut new = template;
        new["agent"]["external_id"] = "this-machine:new-agent".into();
        new["agent"]["name"] = "Brand New Agent".into();
        events.insert(0, new);
        let outcome = events.iter().find(|e| e["event_type"] == "arthur.discovery.scan_outcome").unwrap().clone();
        (events, outcome)
    }

    #[gpui_kit::test]
    fn a_new_agent_notifies_once_and_clicking_it_opens_that_agent(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        let first = fixture();
        let mut store = Store::open(&paths.database()).unwrap();
        store.publish(&first).unwrap();
        let (window, view) = open(paths.clone(), cx);
        let key = ScanKey { source_id: pipeline::source_id(), config_name: pipeline::CONFIG_NAME.into() };

        // The first scan is the baseline: a line in the window, no OS notification.
        let outcome = first.iter().find(|e| e["event_type"] == "arthur.discovery.scan_outcome").unwrap().clone();
        cx.update(|cx| handle_notice(Notice::ScanFinished(key.clone(), outcome), cx));
        assert!(cx.shown_system_notifications().is_empty());

        // The next scan finds one agent it never reported.
        let (events, outcome) = rescan_with_new_agent(&first);
        store.publish(&events).unwrap();
        cx.update(|cx| handle_notice(Notice::ScanFinished(key, outcome), cx));
        let shown = cx.shown_system_notifications();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].title.as_ref(), "New AI agent on this computer");
        assert_eq!(shown[0].body.as_ref(), "Brand New Agent");

        // Clicking it opens that agent.
        cx.update(|cx| view.update(cx, |v, _| v.tab = Page::Settings));
        let click = Click::parse(&shown[0].tag).expect("a click tag");
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| v.show_click(&click, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.tab, Page::Agents);
            assert_eq!(v.selected.as_ref().map(|k| k.1.as_str()), Some("this-machine:new-agent"));
        });
    }

    #[gpui_kit::test]
    fn saving_a_changed_destination_restarts_the_scheduler(cx: &mut TestAppContext) {
        deckard_connectors::register();
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        // No sources and no scan at start, so nothing is scanned here.
        std::fs::write(paths.config(), "version: 1\nschedule:\n  interval: 6h\n  run_on_start: false\n").unwrap();
        let (window, view) = open(paths.clone(), cx);
        let (tx, _rx) = std::sync::mpsc::channel();
        cx.update(|cx| {
            cx.global_mut::<AppState>().notices = Some(tx);
            ensure_scheduler(cx).unwrap();
            assert_eq!(cx.global::<AppState>().starts, 1);
        });

        let panel = cx.update(|cx| view.read(cx).destination.clone());
        cx.update_window(window, |_, window, cx| {
            panel.update(cx, |p, cx| {
                p.set_kind(deckard_core::destination_file::Kind::Webhook, window, cx);
                let url = p.input("url").unwrap();
                url.update(cx, |s, cx| s.set_value("https://hooks.test/deckard", window, cx));
                p.save(window, cx);
            });
        })
        .unwrap();
        assert!(std::fs::read_to_string(paths.config()).unwrap().contains("type: webhook"));
        for _ in 0..500 {
            cx.run_until_parked();
            if cx.update(|cx| cx.global::<AppState>().starts) == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cx.update(|cx| {
            let s = cx.global::<AppState>();
            assert_eq!(s.starts, 2, "the scheduler started again");
            assert!(s.scheduler.is_some() && !s.restarting);
        });

        // The replaced scheduler's own notice of the change is passed over.
        cx.update(|cx| handle_notice(Notice::NeedsRestart("destination".into()), cx));
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(cx.global::<AppState>().starts, 2));

        // Saving it unchanged restarts nothing.
        cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.save(window, cx))).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.global::<AppState>().starts, 2);
            if let Some(s) = cx.global_mut::<AppState>().scheduler.take() {
                s.shutdown();
            }
        });
    }

    #[gpui_kit::test]
    fn settings_switches_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = onboarded(dir.path());
        let (window, view) = open(paths.clone(), cx);
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| {
                v.set_tab(Page::Settings, window, cx);
                v.change_settings(|s| s.notify_failing_scans = true, window, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        let s = paths.settings();
        assert!(s.notify_failing_scans && s.keep_in_background && s.onboarded);
    }
}
