//! The window: the first run's welcome, permissions and first scan, then the agents view.
//!
//! One view owns the screen. A scan runs on GPUI's background executor (it blocks for the
//! few seconds osquery takes) and reports back to the view; a timer re-renders while it
//! runs so its progress counts up.

mod agents;
mod onboarding;

use std::time::{Duration, Instant};

use chrono::Utc;
use deckard_scanner::Bundle;
use deckard_store::{LocalScanRecord, Overview, Store};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::*;
use gpui_kit::*;

use crate::paths::Paths;
use crate::pipeline::{self, Finished};

use agents::AgentsTable;

/// The Wayland app id and the desktop file's name.
pub const APP_ID: &str = "ai.arthur.deckard";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Welcome,
    Permissions,
    /// The first run's scan: progress, then the list, or what went wrong.
    FirstScan,
    Agents,
}

pub struct DeckardView {
    paths: Paths,
    store: Result<Store, String>,
    pub(crate) screen: Screen,
    pub(crate) overview: Option<Overview>,
    pub(crate) last_local: Option<LocalScanRecord>,
    pub(crate) last_elapsed: Option<Duration>,
    pub(crate) table: Entity<TableState<AgentsTable>>,
    pub(crate) selected: Option<(String, String)>,
    /// When the scan in progress started.
    pub(crate) scanning: Option<Instant>,
    /// Why the latest scan failed, until the next one starts.
    pub(crate) scan_error: Option<String>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DeckardView {
    pub fn new(paths: Paths, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = Store::open(&paths.database()).map_err(|e| e.to_string());
        let table = cx.new(|cx| TableState::new(AgentsTable::default(), window, cx));
        let subscriptions = vec![cx.subscribe_in(&table, window, |this, table, event: &TableEvent, _, cx| {
            if let TableEvent::SelectRow(ix) = event {
                this.selected = table.read(cx).delegate().key_at(*ix);
                cx.notify();
            }
        })];
        let screen = if paths.settings().onboarded { Screen::Agents } else { Screen::Welcome };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            paths,
            store,
            screen,
            overview: None,
            last_local: None,
            last_elapsed: None,
            table,
            selected: None,
            scanning: None,
            scan_error: None,
            focus,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// Re-read the inventory into the view.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let Ok(store) = &self.store else { return };
        let now = Utc::now();
        let last_local = store.last_local_scan().ok().flatten();
        match store.overview(now) {
            Ok(o) => {
                if self.selected.as_ref().is_none_or(|k| !o.agents.iter().any(|a| &a.key() == k)) {
                    self.selected = o.agents.iter().find(|a| a.is_current()).map(|a| a.key());
                }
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

    pub(crate) fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = screen;
        if screen == Screen::FirstScan {
            self.start_scan(window, cx);
        }
        if screen == Screen::Agents {
            let focus = self.table.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn start_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning.is_some() {
            return;
        }
        self.scanning = Some(Instant::now());
        self.scan_error = None;
        cx.notify();

        let paths = self.paths.clone();
        let work = cx.background_spawn(async move {
            let bundle = Bundle::locate().map_err(|e| e.to_string())?;
            pipeline::scan_this_machine(&paths, &bundle).map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |view, window, cx| view.finish_scan(result, window, cx));
        })
        .detach();

        // Count the seconds up while it runs.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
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

    fn finish_scan(&mut self, result: Result<Finished, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.scanning = None;
        match &result {
            Ok(done) => {
                eprintln!(
                    "[deckard] scan {} in {:?}: {} rows, {:?} agents, error {:?}",
                    done.record.state,
                    done.elapsed,
                    done.record.rows.unwrap_or(0),
                    done.agents,
                    done.error()
                );
                self.last_elapsed = Some(done.elapsed);
                self.scan_error = done.error().map(str::to_string);
            }
            Err(e) => {
                eprintln!("[deckard] scan could not run: {e}");
                self.scan_error = Some(e.clone());
            }
        }
        self.reload(cx);
        // The first run moves on to the list once a scan worked; a failure stays on the
        // scan screen with the reason and a way to try again.
        if self.screen == Screen::FirstScan && self.scan_error.is_none() {
            let mut s = self.paths.settings();
            s.onboarded = true;
            if let Err(e) = self.paths.save_settings(&s) {
                eprintln!("[deckard] could not save settings: {e}");
            }
            self.go(Screen::Agents, window, cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The first run's steps answer Enter, so they can be gone through from the keyboard.
        if event.keystroke.key != "enter" {
            return;
        }
        match self.screen {
            Screen::Welcome => self.go(Screen::Permissions, window, cx),
            Screen::Permissions => self.go(Screen::FirstScan, window, cx),
            Screen::FirstScan if self.scanning.is_none() && self.scan_error.is_some() => self.start_scan(window, cx),
            _ => {}
        }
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
            (Ok(_), Screen::Agents) => agents::view(self, window, cx).into_any_element(),
        };
        div()
            .id("deckard")
            .key_context("Deckard")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.on_key(e, window, cx)))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(body)
    }
}

pub fn run(paths: Paths) {
    let launched = Instant::now();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_app_identity(APP_ID, "Deckard");
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1240.), px(800.)), cx)),
                titlebar: Some(TitlebarOptions { title: Some("Deckard".into()), ..Default::default() }),
                app_id: Some(APP_ID.into()),
                ..Default::default()
            };
            match gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| DeckardView::new(paths, window, cx))) {
                Ok(_) => eprintln!("[deckard] window open in {:?}", launched.elapsed()),
                Err(e) => {
                    eprintln!("deckard: could not open a window: {e:#}");
                    cx.quit();
                }
            }
        });
}

// ---------------------------------------------------------------- interaction tests
//
// Real input through GPUI Kit's headless test windows: keys are dispatched as platform
// events to whatever has focus, as on a desktop.

#[cfg(test)]
mod tests {
    use super::*;
    // `use gpui_kit::*` glob-imports GPUI's `test` attribute macro, which shadows the
    // built-in `#[test]` that `#[gpui_kit::test]` expands to.
    use ::core::prelude::v1::test;
    use deckard_core::Sink as _;
    use gpui_kit::test::TestWindowExt as _;

    fn open(paths: Paths, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<DeckardView>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            let bounds = Bounds { origin: Point::default(), size: size(px(1240.), px(800.)) };
            gpui_kit::open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                cx,
                move |window, cx| cx.new(|cx| DeckardView::new(paths, window, cx)),
            )
            .expect("test window")
        })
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
        // Enter again would start a real scan; the step after the welcome is enough here.
        cx.update(|cx| assert_eq!(view.read(cx).screen, Screen::Permissions));
    }

    #[gpui_kit::test]
    fn a_later_launch_opens_the_list_and_selecting_a_row_shows_that_agent(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        paths.save_settings(&crate::paths::Settings { onboarded: true }).unwrap();
        let events: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../../store/tests/fixtures/engine-local-scan.json")).unwrap();
        Store::open(&paths.database()).unwrap().publish(&events).unwrap();

        let (window, view) = open(paths, cx);
        cx.update(|cx| {
            let v = view.read(cx);
            assert_eq!(v.screen, Screen::Agents);
            assert_eq!(v.table.read(cx).delegate().names(), ["Claude Code", "Claude in Chrome"]);
            assert_eq!(v.selected.as_ref().map(|k| k.1.ends_with(":claude-code")), Some(true), "the first agent is shown");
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
}
