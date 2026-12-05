//! Settings' Destination: where scans go besides this computer's inventory. None (the
//! default), Elasticsearch, Splunk HEC or a webhook, written to the config's
//! `destination` through `deckard_core::destination_file`, with credentials in the
//! keychain. Saving a changed destination restarts the scheduler, which reads it only at
//! start, as the engine does.

use std::path::PathBuf;
use std::sync::Arc;

use deckard_core::destination_file::{self, Current, Draft, FieldSpec, Kind};
use deckard_core::secrets::SecretStore;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    form::{field, v_form},
    input::{Input, InputEvent, InputState},
    notification::Notification,
    select::{Select, SelectState},
    spinner::Spinner,
    tag::Tag,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::AppState;

pub enum Control {
    Text(Entity<InputState>),
    Select(Entity<SelectState<Vec<String>>>),
}

pub enum Testing {
    Idle,
    Running,
    Done(Result<String, String>),
}

pub struct DestinationPanel {
    config: PathBuf,
    secrets: Arc<dyn SecretStore>,
    /// What the file has.
    pub current: Result<Current, String>,
    /// What the form shows.
    pub kind: Kind,
    pub inputs: Vec<(FieldSpec, Control)>,
    pub testing: Testing,
    pub error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DestinationPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.global::<AppState>();
        let config = state.paths.config();
        let secrets = state.secrets.clone();
        let current = destination_file::read(&config);
        let kind = current.as_ref().map(|c| c.kind).unwrap_or_default();
        let mut this = Self {
            config,
            secrets,
            current,
            kind,
            inputs: Vec::new(),
            testing: Testing::Idle,
            error: None,
            _subscriptions: Vec::new(),
        };
        this.build(window, cx);
        this
    }

    /// The inputs for the chosen kind, filled from the file when it has that kind.
    fn build(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current.as_ref().ok().filter(|c| c.kind == self.kind).cloned().unwrap_or_default();
        let keychain = cx.global::<AppState>().keychain.clone();
        self.inputs = destination_file::fields(self.kind)
            .into_iter()
            .map(|f| {
                let value = current.values.get(f.key).cloned().unwrap_or_default();
                let control = if f.options.is_empty() {
                    let set = current.secrets_set.contains(f.key);
                    Control::Text(cx.new(|cx| {
                        let placeholder = if set { format!("Saved in {keychain}; leave empty to keep it") } else { f.help.to_string() };
                        let mut s = InputState::new(window, cx).masked(f.secret).placeholder(placeholder);
                        s.set_value(value, window, cx);
                        s
                    }))
                } else {
                    let options: Vec<String> = f.options.iter().map(|o| o.to_string()).collect();
                    let ix = options.iter().position(|o| *o == value).unwrap_or(0);
                    Control::Select(cx.new(|cx| SelectState::new(options, Some(IndexPath::new(ix)), window, cx)))
                };
                (f, control)
            })
            .collect();
        self._subscriptions = self
            .inputs
            .iter()
            .filter_map(|(_, c)| match c {
                Control::Text(s) => Some(cx.subscribe_in(s, window, |p: &mut Self, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { secondary, .. } = event {
                        if *secondary { p.test(cx) } else { p.save(window, cx) }
                    }
                })),
                Control::Select(_) => None,
            })
            .collect();
    }

    pub fn set_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if kind != self.kind {
            self.kind = kind;
            self.testing = Testing::Idle;
            self.error = None;
            self.build(window, cx);
        }
        cx.notify();
    }

    /// The text input for a field, for tests.
    #[cfg(test)]
    pub fn input(&self, key: &str) -> Option<Entity<InputState>> {
        self.inputs.iter().find_map(|(f, c)| match c {
            Control::Text(s) if f.key == key => Some(s.clone()),
            _ => None,
        })
    }

    pub fn draft(&self, cx: &App) -> Draft {
        let mut d = Draft { kind: self.kind, ..Default::default() };
        for (f, c) in &self.inputs {
            let value = match c {
                Control::Text(s) => s.read(cx).value().trim().to_string(),
                // The default goes unwritten.
                Control::Select(s) => s.read(cx).selected_value().cloned().filter(|v| v != f.options[0]).unwrap_or_default(),
            };
            if value.is_empty() {
                continue;
            }
            if f.secret {
                d.secrets.insert(f.key.to_string(), value);
            } else {
                d.values.insert(f.key.to_string(), value);
            }
        }
        d
    }

    /// Try the form's destination without saving it, off the UI thread.
    pub fn test(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        self.testing = Testing::Running;
        self.error = None;
        cx.notify();
        let (config, secrets) = (self.config.clone(), self.secrets.clone());
        let work = cx.background_spawn(async move { destination_file::test(&config, &draft, secrets.as_ref()) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                p.testing = Testing::Done(result);
                cx.notify();
            });
        })
        .detach();
    }

    /// Write the form into the config; a changed destination restarts the scheduler.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        match destination_file::save(&self.config, &draft, self.secrets.as_ref()) {
            Err(why) => self.error = Some(why),
            Ok(changed) => {
                self.error = None;
                self.testing = Testing::Idle;
                self.current = destination_file::read(&self.config);
                self.build(window, cx);
                if changed {
                    super::restart_scheduler(cx);
                }
                let (title, body) = match self.kind {
                    Kind::None => ("Destination removed", "Scans go to this computer's inventory only.".to_string()),
                    k => ("Destination saved", format!("Scans go to {} as well as this computer's inventory.", k.label())),
                };
                window.push_notification(Notification::success(body).title(title), cx);
            }
        }
        cx.notify();
    }
}

impl Render for DestinationPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keychain = cx.global::<AppState>().keychain.clone();
        let other = match &self.current {
            Ok(c) => c.other.clone().map(|t| {
                format!("The config sends scans to a {t} destination, which this screen can't edit. Saving here replaces it.")
            }),
            Err(e) => Some(format!("Deckard can't read its destination: {e}")),
        };
        let kinds = h_flex().gap_2().children(Kind::ALL.into_iter().map(|k| {
            let id = SharedString::from(format!("destination-{}", k.type_name().unwrap_or("none")));
            Button::new(id)
                .small()
                .label(k.label())
                .when(k == self.kind, |b| b.primary())
                .when(k != self.kind, |b| b.outline())
                .on_click(cx.listener(move |p, _, window, cx| p.set_kind(k, window, cx)))
        }));

        let mut form = v_form();
        for (f, c) in &self.inputs {
            let label = if f.required { f.label.to_string() } else { format!("{} (optional)", f.label) };
            let control = match c {
                Control::Text(s) => Input::new(s).id(SharedString::from(format!("destination-field-{}", f.key))).into_any_element(),
                Control::Select(s) => Select::new(s).into_any_element(),
            };
            let mut fld = field().label(label).child(control);
            if !f.help.is_empty() && !f.secret {
                fld = fld.description(f.help);
            }
            form = form.child(fld);
        }

        let test_box = match &self.testing {
            Testing::Idle => None,
            Testing::Running => Some(
                h_flex().id("destination-test").gap_2().items_center().text_sm().child(Spinner::new()).child("Testing…"),
            ),
            Testing::Done(r) => Some(
                h_flex()
                    .id("destination-test")
                    .p_3()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if r.is_ok() { cx.theme().success } else { cx.theme().danger })
                    .text_sm()
                    .child(if r.is_ok() { Tag::success().small().child("Connected") } else { Tag::danger().small().child("Failed") })
                    .child(div().flex_1().child(match r {
                        Ok(m) | Err(m) => m.clone(),
                    })),
            ),
        };
        let testing = matches!(self.testing, Testing::Running);
        let remote = self.kind != Kind::None;

        v_flex()
            .id("destination")
            .gap_3()
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                "Every scan is kept in this computer's inventory. A destination gets each scan's events too, as the \
                 Arthur Engine sends them; if it can't be reached, the inventory still gets the scan.",
            ))
            .children(other.map(|o| div().id("destination-other").text_sm().text_color(cx.theme().warning).child(o)))
            .child(kinds)
            .when(remote, |c| {
                c.child(form).child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!(
                    "Keys and tokens are kept in {keychain}, never in Deckard's config file."
                )))
            })
            .children(self.error.clone().map(|why| {
                div().id("destination-error").text_sm().text_color(cx.theme().danger).whitespace_normal().child(why)
            }))
            .children(test_box)
            .child(
                h_flex()
                    .gap_2()
                    .when(remote, |h| {
                        h.child(
                            Button::new("test-destination")
                                .label("Test")
                                .loading(testing)
                                .disabled(testing)
                                .on_click(cx.listener(|p, _, _, cx| p.test(cx))),
                        )
                    })
                    .child(
                        Button::new("save-destination")
                            .primary()
                            .label("Save destination")
                            .on_click(cx.listener(|p, _, window, cx| p.save(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use crate::paths::{Paths, Settings};
    use crate::ui::{DeckardView, Page};

    const CONFIG: &str = "# kept\nversion: 1\nschedule:\n  interval: 6h\n  run_on_start: false\nemit_scan_outcomes: true\n";

    fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Paths, AnyWindowHandle, Entity<DestinationPanel>) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        paths.save_settings(&Settings { onboarded: true, ..Default::default() }).unwrap();
        std::fs::write(paths.config(), CONFIG).unwrap();
        let fake = Arc::new(crate::ui::sources::tests::FakeSources::default());
        let (window, view) = crate::ui::tests::open_with(paths.clone(), fake, cx);
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v: &mut DeckardView, cx| v.set_tab(Page::Settings, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        let panel = cx.update(|cx| view.read(cx).destination.clone());
        (dir, paths, window, panel)
    }

    fn type_into(window: AnyWindowHandle, panel: &Entity<DestinationPanel>, key: &str, text: &str, cx: &mut TestAppContext) {
        let input = cx.update(|cx| panel.read(cx).input(key)).unwrap_or_else(|| panic!("no {key} field"));
        cx.update_window(window, |_, window, cx| input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx))).unwrap();
    }

    fn act(window: AnyWindowHandle, panel: &Entity<DestinationPanel>, cx: &mut TestAppContext, f: impl FnOnce(&mut DestinationPanel, &mut Window, &mut Context<DestinationPanel>)) {
        cx.update_window(window, |_, window, cx| {
            panel.update(cx, |p, cx| f(p, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn secret(cx: &mut TestAppContext, key: &str) -> Option<String> {
        cx.update(|cx| cx.global::<AppState>().secrets.get(key).unwrap())
    }

    /// One connection answered with `status` and `body`.
    fn serve(status: u16, body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf);
            let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(reply.as_bytes());
        });
        base
    }

    #[gpui_kit::test]
    fn none_is_the_default_and_a_splunk_destination_saves_its_token_to_the_keychain(cx: &mut TestAppContext) {
        let (_dir, paths, window, panel) = open(cx);
        cx.update(|cx| {
            let p = panel.read(cx);
            assert_eq!(p.kind, Kind::None);
            assert!(p.inputs.is_empty());
        });
        act(window, &panel, cx, |p, window, cx| p.set_kind(Kind::SplunkHec, window, cx));
        type_into(window, &panel, "url", "https://splunk.test:8088/services/collector/event", cx);
        type_into(window, &panel, "token", "hec-token-1", cx);
        type_into(window, &panel, "index", "deckard", cx);
        act(window, &panel, cx, |p, window, cx| p.save(window, cx));

        cx.update(|cx| assert_eq!(panel.read(cx).error, None));
        let text = std::fs::read_to_string(paths.config()).unwrap();
        assert!(text.starts_with(CONFIG), "the rest of the file is kept: {text}");
        assert!(text.contains("  type: splunk_hec\n"), "{text}");
        assert!(text.contains("token: {secret: \"destination/token\"}"), "{text}");
        assert!(!text.contains("hec-token-1"), "the token never lands in the file");
        assert_eq!(secret(cx, "destination/token").as_deref(), Some("hec-token-1"));

        // Reopened, the form shows what was saved, and the token only as saved.
        cx.update(|cx| {
            let p = panel.read(cx);
            assert_eq!(p.kind, Kind::SplunkHec);
            assert_eq!(p.input("index").unwrap().read(cx).value().as_ref(), "deckard");
            assert_eq!(p.input("token").unwrap().read(cx).value().as_ref(), "");
        });

        // None takes the block out and forgets the token.
        act(window, &panel, cx, |p, window, cx| {
            p.set_kind(Kind::None, window, cx);
            p.save(window, cx);
        });
        assert_eq!(std::fs::read_to_string(paths.config()).unwrap(), CONFIG);
        assert_eq!(secret(cx, "destination/token"), None);
    }

    #[gpui_kit::test]
    fn an_invalid_elasticsearch_form_says_why_and_writes_nothing(cx: &mut TestAppContext) {
        let (_dir, paths, window, panel) = open(cx);
        act(window, &panel, cx, |p, window, cx| p.set_kind(Kind::Elasticsearch, window, cx));
        type_into(window, &panel, "url", "https://es.test:9200", cx);
        type_into(window, &panel, "username", "elastic", cx);
        act(window, &panel, cx, |p, window, cx| p.save(window, cx));
        let error = cx.update(|cx| panel.read(cx).error.clone()).expect("an error");
        assert!(error.contains("set api_key, or both username and password"), "{error}");
        assert_eq!(std::fs::read_to_string(paths.config()).unwrap(), CONFIG);
        assert_eq!(secret(cx, "destination/password"), None);
    }

    #[gpui_kit::test]
    fn test_reaches_the_destination_without_saving_it(cx: &mut TestAppContext) {
        let (_dir, paths, window, panel) = open(cx);
        let base = serve(400, r#"{"text": "No data", "code": 5}"#);
        act(window, &panel, cx, |p, window, cx| p.set_kind(Kind::SplunkHec, window, cx));
        type_into(window, &panel, "url", &format!("{base}/services/collector/event"), cx);
        type_into(window, &panel, "token", "hec-token-2", cx);
        act(window, &panel, cx, |p, _, cx| p.test(cx));
        // The probe runs on a background thread against a real socket.
        for _ in 0..200 {
            cx.run_until_parked();
            if !cx.update(|cx| matches!(panel.read(cx).testing, Testing::Running)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.update(|cx| match &panel.read(cx).testing {
            Testing::Done(Ok(m)) => assert!(m.contains("accepted the token"), "{m}"),
            Testing::Done(Err(e)) => panic!("the test failed: {e}"),
            _ => panic!("the test never finished"),
        });
        assert_eq!(std::fs::read_to_string(paths.config()).unwrap(), CONFIG, "a test saves nothing");
        assert_eq!(secret(cx, "destination/token"), None);
    }

    #[gpui_kit::test]
    fn a_webhook_keeps_its_authorization_header_in_the_keychain(cx: &mut TestAppContext) {
        let (_dir, paths, window, panel) = open(cx);
        act(window, &panel, cx, |p, window, cx| p.set_kind(Kind::Webhook, window, cx));
        type_into(window, &panel, "url", "https://hooks.test/deckard", cx);
        type_into(window, &panel, "authorization", "Bearer hook-secret", cx);
        act(window, &panel, cx, |p, window, cx| p.save(window, cx));
        let text = std::fs::read_to_string(paths.config()).unwrap();
        assert!(text.contains("  headers:\n    Authorization: {secret: \"destination/authorization\"}\n"), "{text}");
        assert_eq!(secret(cx, "destination/authorization").as_deref(), Some("Bearer hook-secret"));
    }
}
