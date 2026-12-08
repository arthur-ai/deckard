//! Sources: what Deckard scans besides this computer, each with its state and last
//! outcome, and the form that adds, edits and tests one.
//!
//! The form is built from `deckard_core::sources::source_types()`. A vendor that can run as
//! the user's own cloud login (AWS profile or SSO, Google ADC) defaults to it, and the
//! screen says whose identity a scan runs as. Credentials typed here go to the keychain,
//! never into the config file.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use deckard_core::schedule::{ScanState, ScanStatus};
use deckard_core::sources::{Field, FieldKind, SourceDraft, SourceType, TestResult};
use deckard_store::{Overview, SourceSummary};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    form::{field, v_form},
    input::{Input, InputEvent, InputState},
    notification::Notification,
    select::{Select, SelectEvent, SelectState},
    spinner::Spinner,
    switch::Switch,
    tooltip::Tooltip,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::{AppState, theme};
use crate::engine::{self, Sources};
use crate::{fmt, pipeline};

pub enum FieldInput {
    Text(Entity<InputState>),
    Select(Entity<SelectState<Vec<String>>>),
    /// Checked, and whether to write it: a box nobody touched leaves the field out, so
    /// the connector's own default holds.
    Bool { on: bool, write: bool },
}

pub enum Testing {
    Idle,
    Running,
    Done(TestResult),
}

pub struct Editor {
    /// The id of the source being edited; `None` for a new one.
    pub existing: Option<String>,
    pub ty: SourceType,
    /// Adding: which kind of source, changeable. The vendors in the select's order.
    pub kind: Option<(Entity<SelectState<Vec<String>>>, Vec<String>)>,
    pub name: Entity<InputState>,
    pub inputs: Vec<(Field, FieldInput)>,
    /// Scan as the user's own cloud login instead of keys typed here.
    pub use_login: bool,
    pub testing: Testing,
    pub error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub struct SourcesPanel {
    sources: Arc<dyn Sources>,
    pub types: Vec<SourceType>,
    pub list: Result<Vec<SourceDraft>, String>,
    /// The add or edit dialog, when open.
    pub editor: Option<Editor>,
    /// A source whose Remove was clicked once and waits for the confirming click.
    pub confirm_remove: Option<String>,
    pub highlighted: Option<String>,
    /// What the store knows of each source's scans, by source id, and how many agents
    /// each reports now. The window keeps these current.
    pub summaries: std::collections::HashMap<String, SourceSummary>,
    pub agents_now: std::collections::HashMap<String, usize>,
}

pub(crate) fn is_local(d: &SourceDraft) -> bool {
    d.vendor == pipeline::VENDOR
}

pub(crate) fn id_of(d: &SourceDraft) -> String {
    engine::source_id(&d.vendor, &d.name)
}

/// "AWS" or "Google": whose login a vendor's ambient credentials are.
fn cloud(vendor: &str) -> &'static str {
    if vendor.starts_with("aws") {
        "AWS"
    } else if vendor.starts_with("gcp") || vendor.starts_with("google") {
        "Google"
    } else {
        "cloud"
    }
}

/// Whose identity a scan of this source runs as, in words.
pub fn identity(vendor: &str, use_login: bool, fields: &BTreeMap<String, String>, keychain: &str) -> String {
    if vendor == pipeline::VENDOR {
        return "Scans run as you, on this computer.".into();
    }
    if !use_login {
        return format!("Scans run as the credentials entered for this source, kept in {keychain}.");
    }
    match cloud(vendor) {
        "AWS" => {
            let profile = fields
                .get("profile")
                .filter(|p| !p.is_empty())
                .cloned()
                .or_else(|| std::env::var("AWS_PROFILE").ok().filter(|p| !p.is_empty()))
                .unwrap_or_else(|| "default".into());
            format!(
                "Scans run as your own AWS login: the \"{profile}\" profile in ~/.aws (keys, or an SSO \
                 session from `aws sso login`). Deckard sees what that login can see."
            )
        }
        "Google" => "Scans run as your own Google login: the application default credentials from \
                     `gcloud auth application-default login`. Deckard sees what that login can see."
            .into(),
        _ => "Scans run as your own login on this computer.".into(),
    }
}

/// The state of a source's scans, in words.
fn state_text(statuses: &[&ScanStatus], now: DateTime<Utc>) -> Option<String> {
    let s = statuses.iter().min_by_key(|s| match s.state {
        ScanState::Running { .. } => 0,
        ScanState::Due => 1,
        ScanState::Waiting { .. } => 2,
    })?;
    Some(match &s.state {
        ScanState::Running { started_at } => format!("Scanning (started {})", fmt::ago(*started_at, now)),
        ScanState::Due => "Starting soon".into(),
        ScanState::Waiting { next_at } => {
            let mins = ((*next_at - now).num_seconds().max(0) + 59) / 60;
            if mins < 90 {
                format!("Next scan in {mins} min")
            } else {
                format!("Next scan in {} h", (mins + 30) / 60)
            }
        }
    })
}

/// The last outcome, in words, and whether it succeeded.
fn outcome_text(statuses: &[&ScanStatus], now: DateTime<Utc>) -> Option<(bool, String)> {
    let e = statuses.iter().filter_map(|s| s.last_outcome.as_ref()).max_by_key(|e| {
        e.pointer("/observed_at").and_then(Value::as_str).unwrap_or("").to_string()
    })?;
    let ok = e.pointer("/outcome/succeeded").and_then(Value::as_bool).unwrap_or(false);
    let at = e
        .pointer("/observed_at")
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| fmt::ago(t.with_timezone(&Utc), now))
        .unwrap_or_else(|| "recently".into());
    Some(if ok {
        let n = e.pointer("/outcome/records_published").and_then(Value::as_u64).unwrap_or(0);
        (true, format!("Last scan {at}: {}", fmt::plural(n as usize, "agent", "agents")))
    } else {
        let why = e.pointer("/outcome/error").and_then(Value::as_str).unwrap_or("it failed");
        (false, format!("Last scan {at} failed: {why}"))
    })
}

/// A source's state in one pill: scanning, fine with how many agents it sent, failed, or
/// not scanned yet.
pub fn state_pill(source_id: &str, cx: &App) -> Div {
    let state = cx.global::<AppState>();
    let statuses: Vec<&ScanStatus> = engine::statuses_of(&state.statuses, source_id).collect();
    if statuses.iter().any(|s| matches!(s.state, ScanState::Running { .. })) {
        return theme::status_pill("Scanning…", theme::Tone::New, true, cx);
    }
    match outcome_text(&statuses, Utc::now()) {
        None => theme::status_pill("Starting…", theme::Tone::Plain, false, cx),
        Some((false, _)) => theme::status_pill("Failed", theme::Tone::Bad, false, cx),
        Some((true, _)) => {
            let n = statuses
                .iter()
                .filter_map(|s| s.last_outcome.as_ref())
                .filter_map(|e| e.pointer("/outcome/records_published").and_then(Value::as_u64))
                .sum::<u64>();
            theme::status_pill(format!("OK · {}", fmt::plural(n as usize, "agent", "agents")), theme::Tone::Ok, false, cx)
        }
    }
}

/// The groups the catalog sorts sources into, in the order the app shows them.
pub const CLASSES: [(&str, &str); 4] =
    [("cloud", "Cloud"), ("endpoint", "Endpoints (MDM)"), ("siem", "SIEM"), ("network", "Network logs")];

/// The kinds a user can add (not this computer), grouped by class, then by name.
pub fn kind_choices(types: &[SourceType]) -> Vec<SourceType> {
    let rank = |c: &str| CLASSES.iter().position(|(k, _)| *k == c).unwrap_or(CLASSES.len());
    let mut v: Vec<SourceType> = types.iter().filter(|t| t.vendor != pipeline::VENDOR).cloned().collect();
    v.sort_by(|a, b| rank(&a.class).cmp(&rank(&b.class)).then(a.label.to_lowercase().cmp(&b.label.to_lowercase())));
    v
}

/// A kind's name, marked when it's a preview.
pub fn kind_label(t: &SourceType) -> String {
    if t.preview { format!("{} (preview)", t.label) } else { t.label.clone() }
}

/// What a successful test saw: the first agents' names.
fn preview(r: &TestResult) -> Option<String> {
    if !r.ok || r.rows.is_empty() {
        return None;
    }
    let names: Vec<&str> = r
        .rows
        .iter()
        .filter_map(|row| row.get("name").or_else(|| row.pointer("/agent/name")).and_then(Value::as_str))
        .take(5)
        .collect();
    let more = if r.truncated { " and more" } else { "" };
    Some(if names.is_empty() {
        format!("It returned {}{more}.", fmt::plural(r.rows.len(), "agent", "agents"))
    } else {
        format!("It returned {}{more}: {}.", fmt::plural(r.rows.len(), "agent", "agents"), names.join(", "))
    })
}

impl Editor {
    fn new(
        existing: Option<String>,
        ty: SourceType,
        types: &[SourceType],
        draft: &SourceDraft,
        keychain: &str,
        window: &mut Window,
        cx: &mut Context<SourcesPanel>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("e.g. aws-prod");
            s.set_value(draft.name.clone(), window, cx);
            s
        });
        let inputs: Vec<(Field, FieldInput)> = ty
            .fields
            .iter()
            .map(|f| {
                let value = draft.fields.get(&f.key).cloned().unwrap_or_default();
                let input = match &f.kind {
                    FieldKind::Bool => FieldInput::Bool {
                        on: if value.is_empty() {
                            f.help.to_lowercase().contains("defaults to true")
                        } else {
                            matches!(value.to_lowercase().as_str(), "true" | "1" | "yes")
                        },
                        write: !value.is_empty(),
                    },
                    FieldKind::Select(options) => {
                        let ix = options.iter().position(|o| *o == value).unwrap_or(0);
                        let options = options.clone();
                        FieldInput::Select(cx.new(|cx| SelectState::new(options, Some(IndexPath::new(ix)), window, cx)))
                    }
                    FieldKind::Secret => FieldInput::Text(cx.new(|cx| {
                        let placeholder = if existing.is_some() {
                            format!("Saved in {keychain}; leave empty to keep it")
                        } else {
                            String::new()
                        };
                        InputState::new(window, cx).masked(true).placeholder(placeholder)
                    })),
                    FieldKind::Text | FieldKind::List => FieldInput::Text(cx.new(|cx| {
                        let placeholder = if matches!(f.kind, FieldKind::List) { "Separate values with commas" } else { "" };
                        let mut s = InputState::new(window, cx).placeholder(placeholder);
                        s.set_value(value, window, cx);
                        s
                    })),
                };
                (f.clone(), input)
            })
            .collect();
        // A source the user's own login can scan starts that way; an existing one keeps
        // whichever it has: stored keys mean it doesn't use the login.
        let use_login = ty.ambient_credentials && draft.secrets.is_empty();
        // Enter in a text field saves; Ctrl+Enter (Cmd on macOS) tests the connection.
        let mut texts = vec![name.clone()];
        texts.extend(inputs.iter().filter_map(|(_, i): &(Field, FieldInput)| match i {
            FieldInput::Text(s) => Some(s.clone()),
            _ => None,
        }));
        let subscriptions: Vec<Subscription> = texts
            .iter()
            .map(|input| {
                cx.subscribe_in(input, window, |p: &mut SourcesPanel, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { secondary, .. } = event {
                        if *secondary { p.test(cx) } else { p.save(window, cx) }
                    }
                })
            })
            .collect();
        let mut subscriptions = subscriptions;
        let kind = existing.is_none().then(|| {
            let choices = kind_choices(types);
            let labels: Vec<String> = choices.iter().map(kind_label).collect();
            let vendors: Vec<String> = choices.iter().map(|t| t.vendor.clone()).collect();
            let ix = vendors.iter().position(|v| *v == ty.vendor).unwrap_or(0);
            let state = cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(ix)), window, cx));
            subscriptions.push(cx.subscribe_in(&state, window, |p: &mut SourcesPanel, _, event: &SelectEvent<Vec<String>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                let vendor = p.types.iter().find(|t| kind_label(t) == *label).map(|t| t.vendor.clone());
                if let Some(vendor) = vendor {
                    p.switch_kind(&vendor, window, cx);
                }
            }));
            (state, vendors)
        });
        Self { existing, ty, kind, name, inputs, use_login, testing: Testing::Idle, error: None, _subscriptions: subscriptions }
    }

    fn hidden(&self, f: &Field) -> bool {
        self.use_login && matches!(f.kind, FieldKind::Secret)
    }

    /// The draft the form holds, or what's missing from it.
    pub fn draft(&self, cx: &App) -> Result<SourceDraft, String> {
        let mut d = SourceDraft {
            name: self.name.read(cx).value().trim().to_string(),
            vendor: self.ty.vendor.clone(),
            ..Default::default()
        };
        if d.name.is_empty() {
            return Err("Give the source a name.".into());
        }
        for (f, input) in &self.inputs {
            if self.hidden(f) {
                // My login on an existing source: drop its stored keys, or they'd stay in use.
                if self.existing.is_some() {
                    d.clear_secrets.insert(f.key.clone());
                }
                continue;
            }
            let value = match input {
                FieldInput::Text(s) => s.read(cx).value().trim().to_string(),
                FieldInput::Select(s) => s.read(cx).selected_value().cloned().unwrap_or_default(),
                FieldInput::Bool { write: false, .. } => continue,
                FieldInput::Bool { on, .. } => on.to_string(),
            };
            let secret = matches!(f.kind, FieldKind::Secret);
            // An empty secret on an existing source keeps the stored one.
            let may_be_empty = !f.required || (secret && self.existing.is_some());
            if value.is_empty() && !may_be_empty {
                return Err(format!("{} is required.", f.label));
            }
            if value.is_empty() {
                // On update a field left out keeps the file's value; "" clears it.
                if self.existing.is_some() && !secret {
                    d.fields.insert(f.key.clone(), String::new());
                }
                continue;
            }
            if secret {
                d.secrets.insert(f.key.clone(), value);
            } else {
                d.fields.insert(f.key.clone(), value);
            }
        }
        Ok(d)
    }
}

impl SourcesPanel {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sources = cx.global::<AppState>().sources.clone();
        let types = sources.types();
        let mut this = Self {
            sources,
            types,
            list: Ok(Vec::new()),
            editor: None,
            confirm_remove: None,
            highlighted: None,
            summaries: Default::default(),
            agents_now: Default::default(),
        };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list = self.sources.list().map_err(|e| e.0);
        cx.notify();
    }

    pub fn highlight(&mut self, source_id: &str, cx: &mut Context<Self>) {
        self.highlighted = Some(source_id.to_string());
        cx.notify();
    }

    fn type_of(&self, vendor: &str) -> Option<SourceType> {
        self.types.iter().find(|t| t.vendor == vendor).cloned()
    }

    pub fn start_add(&mut self, vendor: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ty) = self.type_of(vendor) else { return };
        let keychain = cx.global::<AppState>().keychain.clone();
        let types = self.types.clone();
        self.confirm_remove = None;
        self.editor = Some(Editor::new(None, ty, &types, &SourceDraft::default(), &keychain, window, cx));
        self.focus_name(window, cx);
        cx.notify();
    }

    /// Open the add dialog on the first kind there is.
    pub fn start_add_any(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = kind_choices(&self.types).first() {
            let vendor = t.vendor.clone();
            self.start_add(&vendor, window, cx);
        }
    }

    /// Change the kind being added, keeping the name typed so far.
    fn switch_kind(&mut self, vendor: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|e| e.ty.vendor == vendor) {
            return;
        }
        let name = self.editor.as_ref().map(|e| e.name.read(cx).value().to_string()).unwrap_or_default();
        self.start_add(vendor, window, cx);
        if let Some(e) = &self.editor {
            e.name.update(cx, |s, cx| s.set_value(name, window, cx));
        }
    }

    pub fn start_edit(&mut self, source_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(list) = &self.list else { return };
        let Some(draft) = list.iter().find(|d| id_of(d) == source_id).cloned() else { return };
        let Some(ty) = self.type_of(&draft.vendor) else { return };
        let keychain = cx.global::<AppState>().keychain.clone();
        let types = self.types.clone();
        self.confirm_remove = None;
        self.editor = Some(Editor::new(Some(source_id.to_string()), ty, &types, &draft, &keychain, window, cx));
        self.focus_name(window, cx);
        cx.notify();
    }

    fn focus_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = &self.editor {
            let focus = e.name.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.confirm_remove = None;
        cx.notify();
    }

    pub fn set_use_login(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.editor {
            e.use_login = on;
            e.testing = Testing::Idle;
        }
        cx.notify();
    }

    /// Try the form's connection without saving it, off the UI thread.
    pub fn test(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.editor else { return };
        let draft = match e.draft(cx) {
            Ok(d) => d,
            Err(why) => {
                e.error = Some(why);
                cx.notify();
                return;
            }
        };
        e.error = None;
        e.testing = Testing::Running;
        cx.notify();
        let existing = e.existing.clone();
        let sources = self.sources.clone();
        let work = cx.background_spawn(async move { sources.test(&draft, existing.as_deref()) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |p, cx| {
                if let Some(e) = &mut p.editor {
                    e.testing = Testing::Done(result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Save the form, have the scheduler pick the change up, and scan a new source.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &mut self.editor else { return };
        let draft = match e.draft(cx) {
            Ok(d) => d,
            Err(why) => {
                e.error = Some(why);
                cx.notify();
                return;
            }
        };
        let saved = match &e.existing {
            Some(id) => self.sources.update(id, &draft).map(|()| None),
            None => self.sources.add(&draft).map(Some),
        };
        match saved {
            Err(why) => {
                e.error = Some(why.0);
                cx.notify();
            }
            Ok(new_id) => {
                self.editor = None;
                self.refresh(cx);
                if let Err(why) = super::reload_config(cx) {
                    window.push_notification(Notification::error(why).title("Deckard couldn't use the changed sources"), cx);
                }
                let title = format!("Saved {}", draft.name);
                match new_id.map(|id| super::scan(cx, Some(&id))) {
                    Some(Err(why)) => window.push_notification(Notification::warning(why).title(title), cx),
                    Some(Ok(())) => window.push_notification(Notification::success("Its first scan has started.").title(title), cx),
                    None => window.push_notification(Notification::success("It's used from the next scan.").title(title), cx),
                }
                cx.notify();
            }
        }
    }

    pub fn remove(&mut self, source_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_remove.as_deref() != Some(source_id) {
            self.confirm_remove = Some(source_id.to_string());
            cx.notify();
            return;
        }
        self.confirm_remove = None;
        match self.sources.remove(source_id) {
            Ok(()) => {
                if self.editor.as_ref().and_then(|e| e.existing.as_deref()) == Some(source_id) {
                    self.editor = None;
                }
                self.refresh(cx);
                if let Err(why) = super::reload_config(cx) {
                    window.push_notification(Notification::error(why), cx);
                }
            }
            Err(why) => window.push_notification(Notification::error(why.0).title("Couldn't remove the source"), cx),
        }
        cx.notify();
    }

    pub fn scan_now(&mut self, source_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(why) = super::scan(cx, Some(source_id)) {
            window.push_notification(Notification::error(why).title("Couldn't start the scan"), cx);
        }
        cx.notify();
    }

    /// Keep the store's view of each source, from the window's overview.
    pub fn set_overview(&mut self, o: &Overview, cx: &mut Context<Self>) {
        self.summaries = o.sources.iter().map(|s| (s.id.clone(), s.clone())).collect();
        self.agents_now.clear();
        for a in o.agents.iter().filter(|a| a.is_current()) {
            *self.agents_now.entry(a.source.id.clone()).or_default() += 1;
        }
        cx.notify();
    }

    fn row(&self, d: &SourceDraft, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Utc::now();
        let id = id_of(d);
        let state = cx.global::<AppState>();
        let statuses: Vec<&ScanStatus> = engine::statuses_of(&state.statuses, &id).collect();
        let ty = self.type_of(&d.vendor);
        let local = is_local(d);
        let label = if local { "This computer".to_string() } else { d.name.clone() };
        let kind = ty.as_ref().map(|t| t.label.clone()).unwrap_or_else(|| d.vendor.clone());
        let use_login = ty.as_ref().is_some_and(|t| t.ambient_credentials) && d.secrets.is_empty();
        let who = identity(&d.vendor, use_login, &d.fields, &state.keychain);
        let next = state_text(&statuses, now);
        let running = statuses.iter().any(|s| matches!(s.state, ScanState::Running { .. }));
        let highlighted = self.highlighted.as_deref() == Some(id.as_str());
        let summary = self.summaries.get(&id);
        let last = summary.and_then(|s| s.last_scan.as_ref());
        let p = theme::palette(cx);
        let muted = cx.theme().muted_foreground;

        let pill = if running {
            theme::status_pill("Scanning…", theme::Tone::New, true, cx)
        } else {
            match last.and_then(|l| l.succeeded) {
                Some(true) => theme::status_pill("Scanning fine", theme::Tone::Ok, false, cx),
                Some(false) => theme::status_pill("Last scan failed", theme::Tone::Bad, false, cx),
                None => theme::status_pill("Not scanned yet", theme::Tone::Plain, false, cx),
            }
        };

        let dash = || "—".to_string();
        let took = last
            .and_then(|l| Some((l.finished_at? - l.started_at?).to_std().ok()?))
            .map(fmt::duration)
            .unwrap_or_else(dash);
        let machines = last
            .and_then(|l| l.device_coverage.as_ref())
            .and_then(|c| {
                let read = c.get("devices_read")?.as_u64()?;
                let scope = c.get("devices_in_scope").and_then(Value::as_u64).unwrap_or(read);
                Some(format!("{read} of {scope}"))
            })
            .unwrap_or_else(dash);
        let facts: Vec<(&str, String)> = vec![
            ("Last scan", last.map(|l| fmt::ago(l.at, now)).unwrap_or_else(dash)),
            ("Took", took),
            ("Agents now", self.agents_now.get(&id).copied().unwrap_or(0).to_string()),
            ("Sent last scan", last.and_then(|l| l.records_published).map(|n| n.to_string()).unwrap_or_else(dash)),
            (
                "Scans",
                summary
                    .map(|s| if s.failed_scans > 0 { format!("{} ({} failed)", s.scans, s.failed_scans) } else { s.scans.to_string() })
                    .unwrap_or_else(|| "0".into()),
            ),
            ("Last success", summary.and_then(|s| s.last_success_at).map(|t| fmt::ago(t, now)).unwrap_or_else(dash)),
            ("Next scan", next.map(|n| n.trim_start_matches("Next scan ").to_string()).unwrap_or_else(dash)),
            ("Machines read", machines),
        ];
        let grid = h_flex().flex_wrap().gap_y_3().children(facts.into_iter().map(|(k, v)| {
            v_flex()
                .w(px(150.))
                .pr_3()
                .child(div().text_xs().text_color(muted).child(k))
                .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(v))
        }));

        let block = |title: String, note: &str, body: AnyElement| {
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1()
                        .text_size(px(13.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_color(muted).child(note.to_string())),
                )
                .child(body)
        };
        let error = last.filter(|l| l.succeeded == Some(false)).map(|l| {
            div()
                .id(SharedString::from(format!("source-error-{id}")))
                .px_3()
                .py(px(10.))
                .rounded(px(8.))
                .bg(p.bad_soft)
                .text_color(p.bad)
                .text_size(px(13.))
                .child(match (&l.error, &l.error_code) {
                    (Some(e), Some(c)) => format!("{e} ({c})"),
                    (Some(e), None) => e.clone(),
                    (None, Some(c)) => c.clone(),
                    (None, None) => "The last scan failed.".into(),
                })
        });
        let unreadable: Vec<Value> = last
            .and_then(|l| l.device_coverage.as_ref())
            .and_then(|c| c.get("unreadable_devices"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let n_unreadable = last.map(|l| l.devices_unreadable()).unwrap_or(0);
        let machines_block = (n_unreadable > 0).then(|| {
            let cell = |w: f32, t: String| div().w(px(w)).flex_none().truncate().pr_2().child(t);
            let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("—").to_string();
            block(
                format!("{} unreadable", fmt::plural(n_unreadable as usize, "machine", "machines")),
                "— where unmanaged AI could be.",
                v_flex()
                    .text_size(px(13.))
                    .child(
                        h_flex()
                            .text_xs()
                            .text_color(muted)
                            .pb_1()
                            .child(cell(180., "Machine".into()))
                            .child(cell(180., "Where".into()))
                            .child(cell(200., "Why".into()))
                            .child(cell(130., "Last reported".into())),
                    )
                    .children(unreadable.iter().map(|v| {
                        let name = v.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| s(v, "device_key"));
                        let last_reported = v
                            .get("last_reported")
                            .and_then(Value::as_str)
                            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                            .map(|t| fmt::ago(t.with_timezone(&Utc), now))
                            .unwrap_or_else(|| "—".into());
                        h_flex()
                            .py(px(5.))
                            .border_t_1()
                            .border_color(cx.theme().table_row_border)
                            .child(cell(180., name))
                            .child(cell(180., s(v, "location")))
                            .child(cell(200., s(v, "reason").replace('_', " ")))
                            .child(cell(130., last_reported))
                    }))
                    .into_any_element(),
            )
        });
        let scopes: Vec<String> = last
            .map(|l| {
                l.denied_scopes
                    .iter()
                    .map(|v| match (v.get("scope").and_then(Value::as_str), v.get("reason").and_then(Value::as_str)) {
                        (Some(s), Some(r)) => format!("{s} · {}", r.replace('_', " ")),
                        (Some(s), None) => s.to_string(),
                        _ => v.to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let scopes_block = (!scopes.is_empty()).then(|| {
            block(
                format!("{} refused", fmt::plural(scopes.len(), "scope", "scopes")),
                "— agents there are invisible to Deckard.",
                v_flex()
                    .gap_1()
                    .children(scopes.into_iter().map(|t| div().font_family(theme::mono(cx)).text_size(px(12.5)).child(t)))
                    .into_any_element(),
            )
        });
        let failed = last.map(|l| l.records_failed).unwrap_or(0);
        let failed_block = (failed > 0).then(|| {
            block(
                format!("{} not delivered", fmt::plural(failed as usize, "agent", "agents")),
                "— the source found them, but they didn't reach the inventory.",
                div().into_any_element(),
            )
        });
        let history = summary.filter(|s| !s.recent.is_empty()).map(|s| {
            let ticks: Vec<_> = s.recent.iter().rev().cloned().collect();
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(format!("Last {} scans, oldest first", ticks.len())))
                .child(h_flex().gap(px(3.)).children(ticks.into_iter().enumerate().map(|(i, t)| {
                    let ok = t.succeeded != Some(false);
                    let tip = format!(
                        "{} · {}",
                        fmt::exact(t.at),
                        if ok {
                            fmt::plural(t.records_published.unwrap_or(0) as usize, "agent", "agents")
                        } else {
                            format!("failed{}", t.error_code.map(|c| format!(" ({c})")).unwrap_or_default())
                        }
                    );
                    div()
                        .id(SharedString::from(format!("tick-{id}-{i}")))
                        .w(px(8.))
                        .h(px(18.))
                        .rounded(px(2.))
                        .bg(if ok { p.ok } else { p.bad })
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })))
        });

        let meta = [Some(kind), summary.and_then(|s| s.config_name.clone()).map(|c| format!("config {c}"))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let (scan_id, edit_id) = (id.clone(), id.clone());
        v_flex()
            .id(SharedString::from(format!("source-{id}")))
            .px(px(18.))
            .py_4()
            .gap(px(14.))
            .rounded(px(16.))
            .bg(p.surface)
            .border_1()
            .border_color(if highlighted { cx.theme().primary } else { cx.theme().border })
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .child(theme::heading(label, 22.))
                            .child(div().mt(px(2.)).text_size(px(12.5)).text_color(muted).child(meta))
                            .child(div().text_size(px(12.5)).text_color(muted).child(who)),
                    )
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .items_center()
                            .child(pill)
                            .child(
                                Button::new(SharedString::from(format!("scan-{id}")))
                                    .outline()
                                    .small()
                                    .label(if running { "Scanning…" } else { "Scan now" })
                                    .loading(running)
                                    .disabled(running)
                                    .on_click(cx.listener(move |p, _, window, cx| p.scan_now(&scan_id, window, cx))),
                            )
                            .when(!local, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!("edit-{id}")))
                                        .outline()
                                        .small()
                                        .label("Edit")
                                        .on_click(cx.listener(move |p, _, window, cx| p.start_edit(&edit_id, window, cx))),
                                )
                            }),
                    ),
            )
            .child(grid)
            .children(error)
            .children(machines_block)
            .children(scopes_block)
            .children(failed_block)
            .children(history)
    }

    /// The add or edit dialog, centred over the window, when one is open. Built here, in
    /// the panel's context, and shown by the window over whatever screen it's on.
    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let e = self.editor.as_ref()?;
        let keychain = cx.global::<AppState>().keychain.clone();
        let warning = cx.global::<AppState>().keychain_warning.clone();
        let p = theme::palette(cx);
        let title = match &e.existing {
            Some(_) => format!("Edit {}", e.name.read(cx).value()),
            None => "Add source".to_string(),
        };
        let fields_now: BTreeMap<String, String> = e
            .inputs
            .iter()
            .filter_map(|(f, i)| match i {
                FieldInput::Text(s) if !matches!(f.kind, FieldKind::Secret) => Some((f.key.clone(), s.read(cx).value().to_string())),
                _ => None,
            })
            .collect();
        let who = identity(&e.ty.vendor, e.use_login, &fields_now, &keychain);
        let shows_secrets = e.inputs.iter().any(|(f, _)| matches!(f.kind, FieldKind::Secret) && !e.hidden(f));

        let mut form = v_form();
        if let Some((kind, _)) = &e.kind {
            form = form.child(field().label("Kind").child(Select::new(kind).id("source-kind")));
        } else {
            form = form.child(field().label("Kind").child(div().text_sm().child(kind_label(&e.ty))));
        }
        let mut name = field().label("Name").child(Input::new(&e.name).id("source-name"));
        if e.existing.is_none() {
            name = name.description("How Deckard names it. It can't be changed later.");
        }
        form = form.child(name);
        for (ix, (f, input)) in e.inputs.iter().enumerate() {
            if e.hidden(f) {
                continue;
            }
            let label = if f.required { f.label.clone() } else { format!("{} (optional)", f.label) };
            let control = match input {
                FieldInput::Text(s) => Input::new(s).id(SharedString::from(format!("field-{}", f.key))).into_any_element(),
                FieldInput::Select(s) => Select::new(s).into_any_element(),
                FieldInput::Bool { on, .. } => Checkbox::new(SharedString::from(format!("field-{}", f.key)))
                    .checked(*on)
                    .label(f.label.clone())
                    .on_click(cx.listener(move |p, on: &bool, _, cx| {
                        if let Some(e) = &mut p.editor {
                            if let Some((_, FieldInput::Bool { on: b, write })) = e.inputs.get_mut(ix) {
                                *b = *on;
                                *write = true;
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            };
            let is_bool = matches!(input, FieldInput::Bool { .. });
            let mut fld = if is_bool { field() } else { field().label(label) }.child(control);
            if !f.help.is_empty() {
                fld = fld.description(f.help.clone());
            }
            form = form.child(fld);
        }

        let test_box = match &e.testing {
            Testing::Idle => None,
            Testing::Running => Some(
                h_flex()
                    .id("test-result")
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .child(Spinner::new())
                    .child("Testing the connection…"),
            ),
            Testing::Done(r) => Some(
                h_flex()
                    .id("test-result")
                    .px_3()
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(if r.ok { p.ok_soft } else { p.bad_soft })
                    .text_size(px(13.))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if r.ok { p.ok } else { p.bad })
                                            .child(if r.ok { "Connected." } else { "It didn't connect." }),
                                    )
                                    .child(r.message.clone()),
                            )
                            .children(preview(r).map(|t| div().text_color(p.ink_soft).child(t))),
                    ),
            ),
        };
        let testing = matches!(e.testing, Testing::Running);
        let editing = e.existing.clone();
        let confirming = editing.is_some() && self.confirm_remove == editing;

        let body = v_flex()
            .id("source-form")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(22.))
            .pt_4()
            .pb_1()
            .gap(px(14.))
            .when(e.ty.ambient_credentials, |c| {
                c.child(
                    Switch::new("use-login")
                        .checked(e.use_login)
                        .label(format!("Use my {} login", cloud(&e.ty.vendor)))
                        .on_click(cx.listener(|p, on: &bool, _, cx| p.set_use_login(*on, cx))),
                )
            })
            .child(div().id("source-identity").text_sm().text_color(cx.theme().muted_foreground).child(who))
            .child(form)
            .when(shows_secrets, |c| {
                c.child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!(
                    "Keys are kept in {keychain}, never in Deckard's config file."
                )))
                .children(warning.map(|w| div().text_xs().text_color(p.warn).child(w)))
            })
            .children(e.error.clone().map(|why| div().id("form-error").text_sm().text_color(p.bad).child(why)))
            .children(test_box);

        let foot = h_flex()
            .gap_2()
            .items_center()
            .px(px(22.))
            .pt(px(14.))
            .pb(px(16.))
            .mt_3()
            .border_t_1()
            .border_color(cx.theme().table_row_border)
            .children(editing.map(|id| {
                Button::new("remove-source")
                    .ghost()
                    .danger()
                    .label(if confirming { "Click again to remove" } else { "Remove source" })
                    .on_click(cx.listener(move |p, _, window, cx| p.remove(&id, window, cx)))
            }))
            .child(div().flex_1())
            .child(Button::new("cancel-source").ghost().label("Cancel").on_click(cx.listener(|p, _, _, cx| p.cancel(cx))))
            .child(
                Button::new("test-source")
                    .outline()
                    .label("Test connection")
                    .loading(testing)
                    .disabled(testing)
                    .on_click(cx.listener(|p, _, _, cx| p.test(cx))),
            )
            .child(
                Button::new("save-source")
                    .primary()
                    .label(if e.existing.is_some() { "Save" } else { "Add source" })
                    .on_click(cx.listener(|p, _, window, cx| p.save(window, cx))),
            );

        let card = theme::dialog_card(520., cx)
            .id("source-dialog")
            .child(theme::dialog_head(
                None,
                title,
                Some(div().mt_1().text_size(px(12.5)).text_color(cx.theme().muted_foreground).child(format!(
                    "Tested before it's saved. Credentials stay in {keychain}."
                ))),
                Button::new("close-source")
                    .outline()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|p, _, _, cx| p.cancel(cx))),
                cx,
            ))
            .child(body)
            .child(foot);
        let scrim = theme::scrim("source-scrim", cx).on_click(cx.listener(|p, _, _, cx| p.cancel(cx)));
        Some(theme::centred("source-dialog-layer", scrim, card).into_any_element())
    }
}

impl Render for SourcesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = match &self.list {
            Ok(l) => {
                let mut l = l.clone();
                // This computer first, then by name.
                l.sort_by_key(|d| (!is_local(d), d.name.to_lowercase()));
                l.iter().map(|d| self.row(d, cx).into_any_element()).collect::<Vec<_>>()
            }
            Err(e) => vec![div()
                .text_color(cx.theme().danger)
                .child(format!("Deckard can't read its sources: {e}"))
                .into_any_element()],
        };
        v_flex()
            .id("sources")
            .size_full()
            .overflow_y_scroll()
            .pt_4()
            .pb_6()
            .gap_3()
            .child(
                h_flex()
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .child(theme::heading("Sources", 28.))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Where Deckard looks for AI agents: this computer, and the cloud accounts you add."),
                            ),
                    )
                    .child(Button::new("add-source").primary().label("Add source").on_click(cx.listener(|p, _, window, cx| {
                        p.start_add_any(window, cx)
                    }))),
            )
            .children(list)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use deckard_core::sources::SourceError;
    use gpui_kit::test::TestWindowExt as _;
    use std::sync::Mutex;

    use crate::paths::{Paths, Settings};
    use crate::ui::{DeckardView, Page};

    /// Sources kept in memory, with AWS's form as the engine gives it, roughly.
    #[derive(Default)]
    pub struct FakeSources {
        pub saved: Mutex<Vec<SourceDraft>>,
        pub tested: Mutex<Vec<SourceDraft>>,
    }

    fn f(key: &str, label: &str, kind: FieldKind, required: bool) -> Field {
        Field { key: key.into(), label: label.into(), kind, required, help: String::new() }
    }

    impl Sources for FakeSources {
        fn types(&self) -> Vec<SourceType> {
            vec![
                SourceType { vendor: "local".into(), label: "This computer".into(), fields: vec![], ambient_credentials: true, class: "endpoint".into(), preview: false },
                SourceType {
                    vendor: "aws_bedrock".into(),
                    label: "AWS Bedrock".into(),
                    fields: vec![
                        f("regions", "Regions", FieldKind::List, true),
                        f("access_key_id", "Access key ID", FieldKind::Secret, true),
                        f("secret_access_key", "Secret access key", FieldKind::Secret, true),
                    ],
                    ambient_credentials: true,
                    class: "cloud".into(),
                    preview: true,
                },
            ]
        }
        fn list(&self) -> Result<Vec<SourceDraft>, SourceError> {
            let mut l = vec![SourceDraft { name: "this-machine".into(), vendor: "local".into(), ..Default::default() }];
            l.extend(self.saved.lock().unwrap().iter().map(|d| SourceDraft {
                // As the real list: secret keys present, values never.
                secrets: d.secrets.keys().map(|k| (k.clone(), String::new())).collect(),
                ..d.clone()
            }));
            Ok(l)
        }
        fn add(&self, draft: &SourceDraft) -> Result<String, SourceError> {
            self.saved.lock().unwrap().push(draft.clone());
            Ok(id_of(draft))
        }
        fn update(&self, source_id: &str, draft: &SourceDraft) -> Result<(), SourceError> {
            let mut saved = self.saved.lock().unwrap();
            let d = saved.iter_mut().find(|d| id_of(d) == source_id).ok_or_else(|| SourceError("no such source".into()))?;
            *d = draft.clone();
            Ok(())
        }
        fn remove(&self, source_id: &str) -> Result<(), SourceError> {
            self.saved.lock().unwrap().retain(|d| id_of(d) != source_id);
            Ok(())
        }
        fn test(&self, draft: &SourceDraft, _: Option<&str>) -> TestResult {
            self.tested.lock().unwrap().push(draft.clone());
            TestResult {
                ok: true,
                message: "Reached Bedrock in us-east-1 as arn:aws:iam::000000000000:user/test.".into(),
                rows: vec![serde_json::json!({"name": "support-triage"})],
                ..Default::default()
            }
        }
    }

    fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, AnyWindowHandle, Entity<DeckardView>, Arc<FakeSources>) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        paths.save_settings(&Settings { onboarded: true, ..Default::default() }).unwrap();
        let fake = Arc::new(FakeSources::default());
        let (window, view) = crate::ui::tests::open_with(paths, fake.clone(), cx);
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |v, cx| v.set_tab(Page::Sources, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        (dir, window, view, fake)
    }

    fn panel(view: &Entity<DeckardView>, cx: &mut TestAppContext) -> Entity<SourcesPanel> {
        cx.update(|cx| view.read(cx).sources.clone())
    }

    fn type_into(window: AnyWindowHandle, input: &Entity<InputState>, text: &str, cx: &mut TestAppContext) {
        let input = input.clone();
        cx.update_window(window, |_, window, cx| input.update(cx, |s, cx| s.set_value(text.to_string(), window, cx))).unwrap();
    }

    fn text_input(p: &Entity<SourcesPanel>, key: &str, cx: &mut TestAppContext) -> Entity<InputState> {
        cx.update(|cx| {
            let e = p.read(cx).editor.as_ref().unwrap();
            e.inputs
                .iter()
                .find_map(|(f, i)| match i {
                    FieldInput::Text(s) if f.key == key => Some(s.clone()),
                    _ => None,
                })
                .unwrap()
        })
    }

    #[gpui_kit::test]
    fn an_aws_source_defaults_to_my_login_and_saves_no_keys(cx: &mut TestAppContext) {
        let (_dir, window, view, fake) = open(cx);
        let p = panel(&view, cx);
        cx.update_window(window, |_, window, cx| {
            p.update(cx, |p, cx| p.start_add("aws_bedrock", window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            let e = p.read(cx).editor.as_ref().unwrap();
            assert!(e.use_login, "the user's own login is the default");
            let who = identity("aws_bedrock", e.use_login, &BTreeMap::new(), "k");
            assert!(who.contains("your own AWS login"), "{who}");
        });
        let name = cx.update(|cx| p.read(cx).editor.as_ref().unwrap().name.clone());
        type_into(window, &name, "aws-test", cx);
        type_into(window, &text_input(&p, "regions", cx), "us-east-1", cx);

        // Test before saving: runs off the UI thread, then shows what it reached.
        cx.update(|cx| p.update(cx, |p, cx| p.test(cx)));
        cx.run_until_parked();
        cx.update(|cx| {
            let e = p.read(cx).editor.as_ref().unwrap();
            assert!(matches!(&e.testing, Testing::Done(r) if r.ok), "the test finished");
        });
        assert_eq!(fake.tested.lock().unwrap()[0].name, "aws-test");

        cx.update_window(window, |_, window, cx| {
            p.update(cx, |p, cx| p.save(window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        let saved = fake.saved.lock().unwrap().clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].vendor, "aws_bedrock");
        assert_eq!(saved[0].fields.get("regions").map(String::as_str), Some("us-east-1"));
        assert!(saved[0].secrets.is_empty(), "my login needs no keys: {:?}", saved[0].secrets.keys());
        cx.update(|cx| {
            let p = p.read(cx);
            assert!(p.editor.is_none());
            assert_eq!(p.list.as_ref().unwrap().len(), 2);
        });
    }

    #[gpui_kit::test]
    fn keys_are_required_without_my_login_and_go_to_secrets(cx: &mut TestAppContext) {
        let (_dir, window, view, fake) = open(cx);
        let p = panel(&view, cx);
        cx.update_window(window, |_, window, cx| {
            p.update(cx, |p, cx| {
                p.start_add("aws_bedrock", window, cx);
                p.set_use_login(false, cx);
            });
            window.render_frame(cx);
        })
        .unwrap();
        let name = cx.update(|cx| p.read(cx).editor.as_ref().unwrap().name.clone());
        type_into(window, &name, "aws-keys", cx);
        type_into(window, &text_input(&p, "regions", cx), "us-east-1", cx);
        cx.update_window(window, |_, window, cx| p.update(cx, |p, cx| p.save(window, cx))).unwrap();
        cx.update(|cx| {
            let e = p.read(cx).editor.as_ref().expect("still open");
            assert_eq!(e.error.as_deref(), Some("Access key ID is required."));
        });
        type_into(window, &text_input(&p, "access_key_id", cx), "AKIAEXAMPLE", cx);
        type_into(window, &text_input(&p, "secret_access_key", cx), "s3cr3t", cx);
        cx.update_window(window, |_, window, cx| {
            p.update(cx, |p, cx| p.save(window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        let saved = fake.saved.lock().unwrap().clone();
        assert_eq!(saved[0].secrets.get("secret_access_key").map(String::as_str), Some("s3cr3t"));
        assert!(!saved[0].fields.contains_key("secret_access_key"), "a key never lands in the config fields");

        // Editing it keeps the keys unless new ones are typed, and keeps "my login" off.
        let id = id_of(&saved[0]);
        cx.update_window(window, |_, window, cx| p.update(cx, |p, cx| p.start_edit(&id, window, cx))).unwrap();
        cx.update(|cx| assert!(!p.read(cx).editor.as_ref().unwrap().use_login));
        cx.update_window(window, |_, window, cx| p.update(cx, |p, cx| p.save(window, cx))).unwrap();
        let saved = fake.saved.lock().unwrap().clone();
        assert!(saved[0].secrets.is_empty(), "empty secrets on update keep the stored ones");

        // Remove asks for a second click.
        cx.update_window(window, |_, window, cx| p.update(cx, |p, cx| p.remove(&id, window, cx))).unwrap();
        assert_eq!(fake.saved.lock().unwrap().len(), 1);
        cx.update_window(window, |_, window, cx| p.update(cx, |p, cx| p.remove(&id, window, cx))).unwrap();
        assert!(fake.saved.lock().unwrap().is_empty());
    }
}
