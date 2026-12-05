//! Deckard desktop: M0 spike 1, the GPUI shell.
//!
//! A window shaped like Deckard (agents table, Add source form), a tray icon, an OS
//! notification, a window that closes to the tray, and a single instance. Fake data only.
//!
//! Threads:
//!   main      GPUI's event loop. Owns all UI state.
//!   tray      ksni's StatusNotifierItem service (D-Bus), started by `blocking::spawn`.
//!   socket    the single-instance listener.
//!   notify    GPUI's own thread per OS notification, waiting for its click.
//! The other threads talk to GPUI only by sending a `Cmd` down one channel, which a
//! foreground task drains on the main thread.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    form::{field, v_form},
    input::{Input, InputEvent, InputState},
    notification::Notification,
    select::{Select, SelectState},
    tab::{Tab, TabBar},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    *,
};
use gpui_kit::*;
use smol::channel::{Receiver, Sender};

const APP_ID: &str = "deckard-gpui-spike";

#[derive(Debug, Clone, Copy)]
enum Cmd {
    Open,
    ScanNow,
    Quit,
}

// ---------------------------------------------------------------- fake data

#[derive(Clone)]
struct Agent {
    id: usize,
    name: SharedString,
    kind: SharedString,
    location: SharedString,
    first_seen: SharedString,
    last_seen: SharedString,
}

const NAMES: &[(&str, &str, &str)] = &[
    ("Claude Code", "Coding agent", "~/.claude/"),
    ("Codex CLI", "Coding agent", "~/.codex/"),
    ("Cursor", "Coding agent", "/Applications/Cursor.app"),
    ("Hermes Agent", "Personal agent", "~/.local/bin/hermes"),
    ("Pi", "Coding agent", "~/.pi/"),
    ("support-triage", "Bedrock agent", "aws:123456789012/us-east-1"),
    ("invoice-bot", "AgentCore runtime", "aws:123456789012/us-west-2"),
    ("rag-assistant", "Vertex Agent Engine", "gcp:acme-prod/us-central1"),
    ("ops-copilot", "Cloud Run service", "gcp:acme-ops/europe-west1"),
    ("sales-agent", "Vercel project", "vercel:acme/sales"),
];

fn fake_agents(n: usize) -> Vec<Agent> {
    (0..n).map(fake_agent).collect()
}

fn fake_agent(i: usize) -> Agent {
    let (name, kind, loc) = NAMES[i % NAMES.len()];
    let host = i / NAMES.len();
    Agent {
        id: i,
        name: format!("{name} #{host}").into(),
        kind: kind.into(),
        location: if loc.starts_with('~') || loc.starts_with('/') {
            format!("host-{host:03}:{loc}").into()
        } else {
            loc.into()
        },
        first_seen: format!("2026-11-{:02} 09:{:02}", 1 + (i * 7) % 28, i % 60).into(),
        last_seen: format!("2026-12-{:02} 14:{:02}", 1 + i % 5, (i * 13) % 60).into(),
    }
}

// ---------------------------------------------------------------- app-wide state

/// Lives for the whole process, so closing the window loses nothing.
struct AppState {
    agents: Vec<Agent>,
    window: Option<AnyWindowHandle>,
    view: Option<WeakEntity<MainView>>,
    tx: Sender<Cmd>,
    scanning: bool,
}
impl Global for AppState {}

// ---------------------------------------------------------------- table

struct AgentsTable {
    rows: Vec<Agent>,
    columns: Vec<Column>,
}

impl AgentsTable {
    fn new(rows: Vec<Agent>) -> Self {
        let columns = vec![
            Column::new("name", "Name").width(px(200.)).sortable(),
            Column::new("kind", "Kind").width(px(170.)).sortable(),
            Column::new("location", "Location").width(px(280.)).sortable(),
            Column::new("first_seen", "First seen").width(px(140.)).sortable(),
            Column::new("last_seen", "Last seen").width(px(140.)).sortable(),
        ];
        Self { rows, columns }
    }

    fn cell(a: &Agent, col: usize) -> &SharedString {
        match col {
            0 => &a.name,
            1 => &a.kind,
            2 => &a.location,
            3 => &a.first_seen,
            _ => &a.last_seen,
        }
    }
}

impl TableDelegate for AgentsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        self.columns[col_ix].clone()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        match sort {
            ColumnSort::Ascending => self
                .rows
                .sort_by(|a, b| Self::cell(a, col_ix).cmp(Self::cell(b, col_ix))),
            ColumnSort::Descending => self
                .rows
                .sort_by(|a, b| Self::cell(b, col_ix).cmp(Self::cell(a, col_ix))),
            ColumnSort::Default => self.rows.sort_by_key(|a| a.id),
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        Self::cell(&self.rows[row_ix], col_ix).clone()
    }
}

// ---------------------------------------------------------------- main view

const VENDORS: &[&str] = &["aws_bedrock", "gcp_vertex", "splunk_enterprise", "elastic_security"];

struct MainView {
    _subscriptions: Vec<Subscription>,
    tab: usize,
    table: Entity<TableState<AgentsTable>>,
    source_name: Entity<InputState>,
    region: Entity<InputState>,
    vendor: Entity<SelectState<Vec<&'static str>>>,
    error: Option<SharedString>,
}

impl MainView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rows = cx.global::<AppState>().agents.clone();
        let table = cx.new(|cx| TableState::new(AgentsTable::new(rows), window, cx));
        let source_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. aws-prod"));
        let region = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. us-east-1"));
        let vendor = cx.new(|cx| {
            SelectState::new(VENDORS.to_vec(), Some(IndexPath::default()), window, cx)
        });
        // Enter in either text field submits the form.
        let mut subscriptions = Vec::new();
        for input in [&source_name, &region] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save_source(window, cx);
                }
            }));
        }
        // DECKARD_SPIKE_TAB=sources opens on the form with the name field focused, so the
        // live run can be driven from the keyboard (wtype) on Wayland, where nothing here can click.
        let tab = if std::env::var("DECKARD_SPIKE_TAB").as_deref() == Ok("sources") {
            let focus = source_name.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            1
        } else {
            0
        };
        Self {
            _subscriptions: subscriptions,
            tab,
            table,
            source_name,
            region,
            vendor,
            error: None,
        }
    }

    /// Re-read the agents from the app state, as after a scan.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let rows = cx.global::<AppState>().agents.clone();
        self.table.update(cx, |t, cx| {
            t.delegate_mut().rows = rows;
            t.refresh(cx);
        });
        cx.notify();
    }

    fn save_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.source_name.read(cx).value().trim().to_string();
        let region = self.region.read(cx).value().trim().to_string();
        let vendor = self.vendor.read(cx).selected_value().copied();
        self.error = match (name.is_empty(), vendor, region.is_empty()) {
            (true, _, _) => Some("Name is required.".into()),
            (_, None, _) => Some("Pick a source type.".into()),
            (_, Some("aws_bedrock"), true) => Some("Region is required for AWS Bedrock.".into()),
            _ => None,
        };
        if self.error.is_none() {
            window.push_notification(
                Notification::success(format!(
                    "{} (spike: nothing is saved)",
                    vendor.unwrap_or("?")
                ))
                .title(format!("Added source \"{name}\"")),
                cx,
            );
            self.source_name
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.region.update(cx, |s, cx| s.set_value("", window, cx));
        }
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scanning = cx.global::<AppState>().scanning;
        h_flex()
            .px_4()
            .py_3()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().text_xl().font_weight(FontWeight::BOLD).child("Deckard"))
            .child(
                div()
                    .px_2()
                    .rounded_md()
                    .bg(cx.theme().warning)
                    .text_color(cx.theme().warning_foreground)
                    .text_xs()
                    .child("GPUI SPIKE · fake data"),
            )
            .child(div().flex_1())
            .child(
                Button::new("scan-now")
                    .primary()
                    .label(if scanning { "Scanning…" } else { "Scan now" })
                    .loading(scanning)
                    .on_click(cx.listener(|_, _, _, cx| {
                        let _ = cx.global::<AppState>().tx.try_send(Cmd::ScanNow);
                    })),
            )
    }

    fn sources_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .p_4()
            .gap_3()
            .max_w(px(520.))
            .child(
                v_form()
                    .child(field().label("Name").child(Input::new(&self.source_name).id("source-name")))
                    .child(field().label("Source type").child(Select::new(&self.vendor)))
                    .child(field().label("Region").child(Input::new(&self.region).id("region"))),
            )
            .children(self.error.clone().map(|e| {
                div().id("form-error").text_sm().text_color(cx.theme().danger).child(e)
            }))
            .child(
                h_flex().child(
                    Button::new("save-source")
                        .primary()
                        .label("Add source")
                        .on_click(cx.listener(|this, _, window, cx| this.save_source(window, cx))),
                ),
            )
    }
}

impl Render for MainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = cx.global::<AppState>().agents.len();
        let body = match self.tab {
            0 => div()
                .flex_1()
                .p_2()
                .child(DataTable::new(&self.table).stripe(true).bordered(true))
                .into_any_element(),
            _ => self.sources_form(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.header(cx))
            .child(
                TabBar::new("main-tabs")
                    .underline()
                    .px_2()
                    .selected_index(self.tab)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.tab = *ix;
                        cx.notify();
                    }))
                    .child(Tab::new().label(format!("Agents ({count})")))
                    .child(Tab::new().label("Add source")),
            )
            .child(body)
    }
}

// ---------------------------------------------------------------- window, scan, notify

fn open_main(cx: &mut App) {
    let started = Instant::now();
    if let Some(handle) = cx.global::<AppState>().window {
        if handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
        {
            eprintln!(
                "[spike] activated existing window ({} window(s) open)",
                cx.windows().len()
            );
            return;
        }
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1000.), px(680.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("Deckard (GPUI spike)".into()),
            ..Default::default()
        }),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| MainView::new(window, cx))
    }) {
        Ok((handle, view)) => {
            let state = cx.global_mut::<AppState>();
            state.window = Some(handle);
            state.view = Some(view.downgrade());
            eprintln!("[spike] opened window in {:?}", started.elapsed());
        }
        Err(e) => eprintln!("[spike] could not open window: {e:#}"),
    }
}

fn finish_scan(cx: &mut App) {
    let new: Vec<Agent> = {
        let n = cx.global::<AppState>().agents.len();
        (n..n + 3).map(fake_agent).collect()
    };
    let names = new
        .iter()
        .map(|a| a.name.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let state = cx.global_mut::<AppState>();
    state.agents.extend(new);
    state.scanning = false;
    let view = state.view.clone().and_then(|v| v.upgrade());
    let window = state.window;

    if let Some(view) = view {
        view.update(cx, |v, cx| v.reload(cx));
    }
    if let Some(window) = window {
        let _ = window.update(cx, |_, window, cx| {
            window.push_notification(
                Notification::info(names.clone()).title("3 new agents"),
                cx,
            )
        });
    }
    // GPUI's own OS notification API: freedesktop D-Bus on Linux (GPUI uses notify-rust
    // internally), UNUserNotificationCenter on macOS. Works with no window open. Clicking it
    // reaches the `on_system_notification_response` handler in `main`, which opens the window.
    cx.show_system_notification(SystemNotification {
        tag: "new-agents".into(),
        title: "Deckard spike: 3 new agents".into(),
        body: names.into(),
        actions: vec![],
    });
}

// ---------------------------------------------------------------- tray

struct SpikeTray {
    tx: Sender<Cmd>,
}

impl SpikeTray {
    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send_blocking(cmd);
    }
}

impl ksni::Tray for SpikeTray {
    fn id(&self) -> String {
        APP_ID.into()
    }
    fn title(&self) -> String {
        "Deckard (GPUI spike)".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // A 32x32 purple disc, ARGB32 in network byte order, so no icon theme is needed.
        let n = 32i32;
        let mut data = Vec::with_capacity((n * n * 4) as usize);
        for y in 0..n {
            for x in 0..n {
                let (dx, dy) = (x - n / 2, y - n / 2);
                let inside = dx * dx + dy * dy <= (n / 2 - 1) * (n / 2 - 1);
                data.extend_from_slice(if inside { &[255, 124, 58, 237] } else { &[0, 0, 0, 0] });
            }
        }
        vec![ksni::Icon { width: n, height: n, data }]
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Cmd::Open);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            StandardItem {
                label: "Open Deckard (spike)".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Open)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Scan now".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::ScanNow)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

// ---------------------------------------------------------------- single instance

fn headless_idle() -> bool {
    std::env::var("DECKARD_SPIKE_HEADLESS_IDLE").as_deref() == Ok("1")
}

fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("{APP_ID}.sock"))
}

/// If an instance is already running, ask it to show its window and return true.
fn hand_off_to_running_instance() -> bool {
    match UnixStream::connect(socket_path()) {
        Ok(mut stream) => {
            let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
            let _ = writeln!(stream, "open {token}");
            true
        }
        Err(_) => false,
    }
}

fn listen_for_other_instances(tx: Sender<Cmd>) -> anyhow::Result<()> {
    let path = socket_path();
    let _ = std::fs::remove_file(&path); // stale socket from a crash
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok() && line.starts_with("open")
                {
                    eprintln!("[spike] second instance asked to open");
                    let _ = tx.send_blocking(Cmd::Open);
                }
            }
        })?;
    Ok(())
}

// ---------------------------------------------------------------- main

fn main() {
    let launched = Instant::now();
    if hand_off_to_running_instance() {
        eprintln!("[spike] already running: asked it to open its window");
        return;
    }

    let (tx, rx): (Sender<Cmd>, Receiver<Cmd>) = smol::channel::unbounded();
    if let Err(e) = listen_for_other_instances(tx.clone()) {
        eprintln!("[spike] single-instance socket failed: {e:#}");
    }

    use ksni::blocking::TrayMethods as _;
    let _tray = match (SpikeTray { tx: tx.clone() }).spawn() {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("[spike] tray unavailable: {e}");
            None
        }
    };

    // DECKARD_SPIKE_HEADLESS_IDLE=1: drop the display connection (and the GPU) while no window
    // is open, and reconnect to open one. Linux only; see FINDINGS.md.
    let app = if headless_idle() {
        gpui_kit::platform::linux(WindowingModes::all())
    } else {
        gpui_kit::application()
    };
    app.with_assets(gpui_kit::assets::Assets)
        // Keep running with no window open: the tray and the socket can bring one back.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_app_identity(APP_ID, "Deckard (spike)");
            cx.on_window_closed(|cx, id| {
                eprintln!("[spike] window {id:?} closed; {} window(s) left", cx.windows().len());
                if headless_idle() && cx.windows().is_empty() {
                    let switch = cx.request_windowing(WindowingRequest::Headless);
                    cx.spawn(async move |_| {
                        eprintln!("[spike] switch to headless: {:?}", switch.await.map_err(|e| e.to_string()))
                    })
                    .detach();
                }
            })
            .detach();
            // Replaces gpui-component's own handler: this app routes clicks itself.
            cx.on_system_notification_response(|response, cx| {
                eprintln!("[spike] notification clicked: {response:?}");
                let _ = cx.global::<AppState>().tx.try_send(Cmd::Open);
            });
            cx.set_global(AppState {
                agents: fake_agents(200),
                window: None,
                view: None,
                tx: tx.clone(),
                scanning: false,
            });
            open_main(cx);
            eprintln!("[spike] launch to first window: {:?}", launched.elapsed());

            cx.spawn(async move |cx| {
                while let Ok(cmd) = rx.recv().await {
                    eprintln!("[spike] cmd {cmd:?}");
                    match cmd {
                        Cmd::Open => {
                            if headless_idle() {
                                let switch = cx.update(|cx| {
                                    cx.windows().is_empty().then(|| {
                                        cx.request_windowing(WindowingRequest::Windowed(
                                            GraphicalEnvironment::detect(),
                                        ))
                                    })
                                });
                                if let Some(switch) = switch {
                                    let t = Instant::now();
                                    let r = switch.await;
                                    eprintln!(
                                        "[spike] switch to windowed in {:?}: {:?}",
                                        t.elapsed(),
                                        r.map_err(|e| e.to_string())
                                    );
                                }
                            }
                            let _ = cx.update(open_main);
                        }
                        Cmd::ScanNow => {
                            let busy = cx.update(|cx| {
                                let s = cx.global_mut::<AppState>();
                                let busy = s.scanning;
                                s.scanning = true;
                                if let Some(v) = s.view.clone().and_then(|v| v.upgrade()) {
                                    v.update(cx, |_, cx| cx.notify());
                                }
                                busy
                            });
                            if busy {
                                continue;
                            }
                            // Stand-in for a real scan running off the main thread.
                            cx.background_executor()
                                .timer(Duration::from_millis(1500))
                                .await;
                            let _ = cx.update(finish_scan);
                        }
                        Cmd::Quit => {
                            let _ = std::fs::remove_file(socket_path());
                            let _ = cx.update(|cx| cx.quit());
                        }
                    }
                }
            })
            .detach();
        });
}

// ---------------------------------------------------------------- interaction tests
//
// Real input through GPUI Kit's headless test windows: clicks, typing and Enter are
// dispatched as platform events and hit-tested, not called on the view directly.

#[cfg(test)]
mod tests {
    use super::*;
    // `use gpui_kit::*` above glob-imports GPUI's `test` attribute macro, which shadows the
    // built-in `#[test]` that `#[gpui_kit::test]` expands to, and the expansion recurses.
    use ::core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<MainView>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            let (tx, _rx) = smol::channel::unbounded();
            cx.set_global(AppState {
                agents: fake_agents(200),
                window: None,
                view: None,
                tx,
                scanning: false,
            });
            let bounds = Bounds {
                origin: Point::default(),
                size: size(px(1000.), px(680.)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| MainView::new(window, cx)),
            )
            .expect("test window")
        })
    }

    fn names(view: &Entity<MainView>, cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            view.read(cx)
                .table
                .read(cx)
                .delegate()
                .rows
                .iter()
                .map(|a| a.name.to_string())
                .collect()
        })
    }

    #[gpui_kit::test]
    fn clicking_a_header_sort_icon_sorts_the_agents(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let before = names(&view, cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("icon-sort", 0usize), cx);
        })
        .unwrap();
        let after = names(&view, cx);
        let mut sorted = before.clone();
        sorted.sort();
        assert_ne!(before, after, "the click changed nothing");
        assert!(
            after == sorted || after == sorted.iter().rev().cloned().collect::<Vec<_>>(),
            "rows are not sorted by name: {:?}",
            &after[..5]
        );
        assert_eq!(after.len(), 200);
    }

    #[gpui_kit::test]
    fn the_add_source_form_validates_what_is_typed(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.within("main-tabs").click(1usize, cx);
            window.render_frame(cx);

            let error = |cx: &App| view.read(cx).error.as_ref().map(|e| e.to_string());
            window.click("save-source", cx);
            window.render_frame(cx);
            assert_eq!(view.read(cx).tab, 1, "tab click did not switch tabs");
            assert_eq!(error(cx).as_deref(), Some("Name is required."));

            window.click("source-name", cx);
            window.input("aws-prod", cx);
            window.click("save-source", cx);
            assert_eq!(error(cx).as_deref(), Some("Region is required for AWS Bedrock."));

            window.click("region", cx);
            window.input("us-east-1", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.tab, 1);
            assert!(v.error.is_none());
            assert_eq!(v.source_name.read(cx).value(), "", "form not cleared after save");
        });
    }
}
