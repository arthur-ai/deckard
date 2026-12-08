//! The Inbox: failing sources, new agents and risky MCP servers, each open until the
//! user marks it done. What is done is kept in the store, by an id that stays the same
//! while the thing it is about does, so the same failure or agent doesn't come back after
//! the next scan, and a new one does.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use deckard_store::{LocalScanRecord, Overview};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::govern::{self, Govern};
use super::theme::{self, Tone, badge, card, palette};
use super::{DeckardView, Page};
use crate::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Category {
    #[default]
    All,
    Sources,
    Agents,
    Mcp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Source(String),
    Agent((String, String)),
    Mcp((String, String)),
}

#[derive(Clone, Debug)]
pub struct Item {
    /// Stays the same while what it is about does.
    pub id: String,
    pub category: Category,
    pub tone: Tone,
    pub label: &'static str,
    pub title: String,
    pub detail: String,
    pub at: Option<DateTime<Utc>>,
    pub action: Option<Action>,
    pub govern: Option<Govern>,
}

impl Item {
    fn rank(&self) -> u8 {
        match self.tone {
            Tone::Bad => 0,
            Tone::Warn => 1,
            _ => 2,
        }
    }
}

/// Everything the Inbox could hold now, open or done, most pressing first.
pub fn items(o: &Overview, local: Option<&LocalScanRecord>) -> Vec<Item> {
    let mut out = Vec::new();
    let this_computer = super::pipeline::source_id();
    if let Some(l) = local {
        if let Some(error) = &l.error {
            out.push(Item {
                id: format!("local-failed:{error}"),
                category: Category::Sources,
                tone: Tone::Bad,
                label: "Scan failing",
                title: "This computer can't scan".into(),
                detail: format!("{error} Agents it reports are going stale."),
                at: Some(l.finished_at),
                action: Some(Action::Source(this_computer.clone())),
                govern: None,
            });
        } else if !l.blind_spots.is_empty() {
            let spots: Vec<String> = l.blind_spots.iter().map(|(k, _)| k.clone()).collect();
            out.push(Item {
                id: format!("local-blind:{}", spots.join(",")),
                category: Category::Sources,
                tone: Tone::Warn,
                label: "Blind spots",
                title: format!("This computer couldn't look at {}", fmt::plural(spots.len(), "place", "places")),
                detail: l.blind_spots.iter().map(|(k, v)| format!("{k} ({v})")).collect::<Vec<_>>().join(", "),
                at: Some(l.finished_at),
                action: Some(Action::Source(this_computer.clone())),
                govern: None,
            });
        }
    }
    for s in &o.sources {
        let Some(ls) = &s.last_scan else { continue };
        let label = if s.id == this_computer { "This computer".to_string() } else { s.label() };
        let go = Some(Action::Source(s.id.clone()));
        if ls.succeeded == Some(false) {
            let why = ls.error.clone().or(ls.error_code.clone()).unwrap_or_else(|| "The last scan failed.".into());
            out.push(Item {
                id: format!("failing:{}:{}", s.id, ls.error_code.as_deref().unwrap_or(&why)),
                category: Category::Sources,
                tone: Tone::Bad,
                label: "Scan failing",
                title: format!("{label} can't scan"),
                detail: format!("{} Agents it reports are going stale.", why.trim_end_matches('.').to_string() + "."),
                at: Some(ls.at),
                action: go.clone(),
                govern: None,
            });
        }
        if !ls.denied_scopes.is_empty() {
            let n = ls.denied_scopes.len();
            out.push(Item {
                id: format!("scopes:{}:{n}", s.id),
                category: Category::Sources,
                tone: Tone::Warn,
                label: "Scopes refused",
                title: format!("{label} can't read {}", fmt::plural(n, "scope", "scopes")),
                detail: "Agents there are invisible to Deckard until it's given access.".into(),
                at: Some(ls.at),
                action: go.clone(),
                govern: None,
            });
        }
        let unreadable = ls.devices_unreadable();
        if unreadable > 0 {
            out.push(Item {
                id: format!("machines:{}:{unreadable}", s.id),
                category: Category::Sources,
                tone: Tone::Warn,
                label: "Machines unreadable",
                title: format!("{label} couldn't read {}", fmt::plural(unreadable as usize, "machine", "machines")),
                detail: "That's where unmanaged AI could be.".into(),
                at: Some(ls.at),
                action: go.clone(),
                govern: None,
            });
        }
        if ls.records_failed > 0 {
            out.push(Item {
                id: format!("undelivered:{}:{}", s.id, ls.at.timestamp()),
                category: Category::Sources,
                tone: Tone::Warn,
                label: "Not delivered",
                title: format!("{} from {label} not delivered", fmt::plural(ls.records_failed as usize, "agent", "agents")),
                detail: "The source found them, but they didn't reach the inventory.".into(),
                at: Some(ls.at),
                action: go,
                govern: None,
            });
        }
    }
    for a in o.agents.iter().filter(|a| a.is_new && a.is_current()) {
        let f = a.facts();
        let source = a.source.name.clone().unwrap_or_else(|| a.source.id.clone());
        let detail = [f.kind.clone(), Some(f.where_.clone()), Some(f.where_sub.clone()), Some(format!("via {source}"))]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        out.push(Item {
            id: format!("new:{}:{}", a.source.id, a.external_id),
            category: Category::Agents,
            tone: Tone::New,
            label: "New agent",
            title: format!("{} found", a.name),
            detail,
            at: Some(a.first_seen),
            action: Some(Action::Agent(a.key())),
            govern: Some(Govern::agent(a.name.clone(), "inbox")),
        });
    }
    for m in o.mcp_servers.iter().filter(|m| m.is_current()) {
        let source = m.source.name.clone().unwrap_or_else(|| m.source.id.clone());
        let detail = [m.transport(), m.target(), Some(format!("via {source}"))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        if m.is_remote() && m.auth().as_deref() == Some("none") {
            out.push(Item {
                id: format!("mcp-no-auth:{}:{}", m.source.id, m.external_id),
                category: Category::Mcp,
                tone: Tone::Warn,
                label: "No auth",
                title: format!("{} takes requests with no authentication", m.name),
                detail: detail.clone(),
                at: Some(m.last_seen),
                action: Some(Action::Mcp(m.key())),
                govern: Some(Govern::mcp(m.name.clone(), "inbox")),
            });
        }
        if m.is_new {
            out.push(Item {
                id: format!("mcp-new:{}:{}", m.source.id, m.external_id),
                category: Category::Mcp,
                tone: Tone::New,
                label: "New MCP server",
                title: format!("{} found", m.name),
                detail,
                at: Some(m.first_seen),
                action: Some(Action::Mcp(m.key())),
                govern: Some(Govern::mcp(m.name.clone(), "inbox")),
            });
        }
    }
    out.sort_by(|x, y| x.rank().cmp(&y.rank()).then(y.at.cmp(&x.at)));
    out
}

/// The Inbox's own state on the window.
#[derive(Default)]
pub struct State {
    pub done: HashMap<String, DateTime<Utc>>,
    pub show_done: bool,
    pub category: Category,
    /// What the last "mark done" marked, for Undo, and which toast it was.
    pub undo: Option<(Vec<String>, u64)>,
    toasts: u64,
}

impl DeckardView {
    /// The items open now: what the Inbox tab counts.
    pub(crate) fn inbox_open(&self) -> usize {
        let Some(o) = &self.overview else { return 0 };
        items(o, self.last_local.as_ref()).iter().filter(|i| !self.inbox.done.contains_key(&i.id)).count()
    }

    pub(crate) fn load_done(&mut self) {
        if let Ok(store) = &self.store {
            if let Ok(done) = store.acknowledged() {
                self.inbox.done = done;
            }
        }
    }

    pub(crate) fn mark_done(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let now = Utc::now();
        if let Ok(store) = &mut self.store {
            if let Err(e) = store.acknowledge(&ids, now) {
                eprintln!("[deckard] couldn't keep the Inbox items marked done: {e:#}");
            }
        }
        for id in &ids {
            self.inbox.done.insert(id.clone(), now);
        }
        self.inbox.toasts += 1;
        let toast = self.inbox.toasts;
        self.inbox.undo = Some((ids, toast));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                if this.inbox.undo.as_ref().is_some_and(|(_, t)| *t == toast) {
                    this.inbox.undo = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn reopen(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if let Ok(store) = &mut self.store {
            if let Err(e) = store.reopen(&ids) {
                eprintln!("[deckard] couldn't reopen the Inbox items: {e:#}");
            }
        }
        for id in &ids {
            self.inbox.done.remove(id);
        }
        cx.notify();
    }

    fn undo_done(&mut self, cx: &mut Context<Self>) {
        if let Some((ids, _)) = self.inbox.undo.take() {
            self.reopen(ids, cx);
        }
    }

    fn follow(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Source(id) => {
                self.set_tab(Page::Sources, window, cx);
                self.sources.update(cx, |p, cx| p.highlight(id, cx));
            }
            Action::Agent(key) => {
                self.set_tab(Page::Agents, window, cx);
                self.open_agent(key.clone(), window, cx);
            }
            Action::Mcp(key) => self.open_mcp(key.clone(), window, cx),
        }
    }
}

fn pill(id: &'static str, label: String, on: bool, cx: &mut Context<DeckardView>) -> Stateful<Div> {
    let t = cx.theme();
    div()
        .id(id)
        .px_3()
        .py(px(5.))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .map(|d| {
            if on {
                d.bg(t.primary).border_color(t.primary).text_color(t.primary_foreground)
            } else {
                d.bg(palette(cx).surface).border_color(t.border).text_color(t.foreground).hover(|s| s.bg(palette(cx).surface_2))
            }
        })
        .child(label)
}

fn segment(id: &'static str, label: String, on: bool, first: bool, cx: &mut Context<DeckardView>) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .h_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(13.))
        .when(!first, |d| d.border_l_1().border_color(cx.theme().border))
        .when(on, |d| d.bg(palette(cx).accent_soft).font_weight(FontWeight::SEMIBOLD))
        .child(label)
}

pub fn view(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let now = Utc::now();
    let all = view.overview.as_ref().map(|o| items(o, view.last_local.as_ref())).unwrap_or_default();
    let st = &view.inbox;
    let (open, done): (Vec<Item>, Vec<Item>) = all.into_iter().partition(|i| !st.done.contains_key(&i.id));
    let here = if st.show_done { &done } else { &open };
    let count = |c: Category| here.iter().filter(|i| c == Category::All || i.category == c).count();
    let shown: Vec<Item> = here.iter().filter(|i| st.category == Category::All || i.category == st.category).cloned().collect();
    let muted = cx.theme().muted_foreground;

    let cat = |id: &'static str, label: &str, c: Category, cx: &mut Context<DeckardView>| {
        pill(id, format!("{label} {}", count(c)), st.category == c, cx).on_click(cx.listener(move |this, _, _, cx| {
            this.inbox.category = c;
            cx.notify();
        }))
    };
    let ids: Vec<String> = shown.iter().map(|i| i.id.clone()).collect();
    let mark_all = (!st.show_done && !shown.is_empty()).then(|| {
        Button::new("mark-all-done")
            .outline()
            .small()
            .icon(IconName::Check)
            .label(if st.category == Category::All { "Mark all done" } else { "Mark these done" })
            .on_click(cx.listener(move |this, _, _, cx| this.mark_done(ids.clone(), cx)))
    });

    let head = v_flex()
        .gap_1()
        .child(theme::heading("Inbox", 40.))
        .child(div().text_size(px(15.)).text_color(palette(cx).ink_soft).child(format!(
            "{} open. Failing sources, new agents and risky MCP servers land here until you acknowledge them.",
            fmt::plural(open.len(), "item", "items")
        )));

    let segments = h_flex()
        .id("inbox-open-done")
        .h(px(32.))
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(8.))
        .overflow_hidden()
        .bg(palette(cx).surface)
        .child(segment("inbox-open", format!("Open {}", open.len()), !st.show_done, true, cx).on_click(cx.listener(|this, _, _, cx| {
            this.inbox.show_done = false;
            cx.notify();
        })))
        .child(segment("inbox-done", format!("Done {}", done.len()), st.show_done, false, cx).on_click(cx.listener(|this, _, _, cx| {
            this.inbox.show_done = true;
            cx.notify();
        })));

    let toolbar = h_flex()
        .gap_2()
        .flex_wrap()
        .items_center()
        .child(segments)
        .child(div().w_2())
        .child(cat("inbox-all", "All", Category::All, cx))
        .child(cat("inbox-sources", "Sources", Category::Sources, cx))
        .child(cat("inbox-agents", "New agents", Category::Agents, cx))
        .child(cat("inbox-mcp", "MCP servers", Category::Mcp, cx))
        .child(div().flex_1())
        .children(mark_all);

    let list = if shown.is_empty() {
        let text = if st.show_done {
            "Nothing marked done yet."
        } else if open.is_empty() {
            "Nothing needs your attention."
        } else {
            "Nothing open here."
        };
        card(cx).id("inbox-empty").py_10().flex().justify_center().child(theme::heading(text, 24.)).into_any_element()
    } else {
        card(cx)
            .id("inbox-list")
            .overflow_hidden()
            .children(shown.into_iter().enumerate().map(|(ix, item)| {
                let id = item.id.clone();
                let when = match (st.show_done, st.done.get(&item.id), item.at) {
                    (true, Some(d), _) => format!("done {}", fmt::ago(*d, now)),
                    (_, _, Some(at)) => fmt::ago(at, now),
                    _ => String::new(),
                };
                let open_label = match &item.action {
                    Some(Action::Source(_)) => "Open source",
                    Some(Action::Agent(_)) => "View agent",
                    Some(Action::Mcp(_)) => "View server",
                    None => "",
                };
                let action = item.action.clone();
                let govern = item.govern.clone();
                let show_done = st.show_done;
                h_flex()
                    .id(("inbox-item", ix))
                    .gap_3()
                    .items_center()
                    .px_4()
                    .py_3()
                    .when(ix > 0, |d| d.border_t_1().border_color(cx.theme().table_row_border))
                    .hover(|s| s.bg(palette(cx).surface_2))
                    .child(div().w(px(150.)).flex_none().child(badge(item.label, item.tone, cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(item.title.clone()))
                            .child(div().text_size(px(13.)).text_color(muted).child(item.detail.clone())),
                    )
                    .child(div().w(px(96.)).flex_none().text_size(px(13.)).text_color(muted).child(when))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .children(action.map(|a| {
                                Button::new(("inbox-go", ix))
                                    .outline()
                                    .small()
                                    .label(open_label)
                                    .on_click(cx.listener(move |this, _, window, cx| this.follow(&a, window, cx)))
                            }))
                            .children(govern.map(|g| {
                                govern::button(("inbox-govern", ix), cx)
                                    .on_click(cx.listener(move |this, _, _, cx| this.open_govern(g.clone(), cx)))
                            }))
                            .child(if show_done {
                                Button::new(("inbox-reopen", ix))
                                    .ghost()
                                    .small()
                                    .label("Reopen")
                                    .on_click(cx.listener(move |this, _, _, cx| this.reopen(vec![id.clone()], cx)))
                            } else {
                                Button::new(("inbox-ack", ix))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Check)
                                    .label("Acknowledge")
                                    .on_click(cx.listener(move |this, _, _, cx| this.mark_done(vec![id.clone()], cx)))
                            }),
                    )
            }))
            .into_any_element()
    };

    v_flex().id("inbox").w_full().gap_4().child(head).child(toolbar).child(list)
}

/// "Marked done", with Undo, along the bottom of the window.
pub fn toast(view: &DeckardView, cx: &mut Context<DeckardView>) -> Option<Div> {
    let (ids, _) = view.inbox.undo.as_ref()?;
    let t = cx.theme();
    let text = if ids.len() == 1 { "Marked done.".to_string() } else { format!("{} items marked done.", ids.len()) };
    Some(
        div().absolute().bottom_6().left_0().right_0().flex().justify_center().child(
            h_flex()
                .id("inbox-toast")
                .occlude()
                .gap_3()
                .items_center()
                .pl_4()
                .pr_2()
                .py_2()
                .rounded(px(10.))
                .bg(t.primary)
                .text_color(t.primary_foreground)
                .text_size(px(14.))
                .shadow_lg()
                .child(text)
                .child(
                    div()
                        .id("inbox-undo")
                        .px_2()
                        .py_1()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|s| s.bg(t.primary_hover))
                        .child("Undo")
                        .on_click(cx.listener(|this, _, _, cx| this.undo_done(cx))),
                )
                .child(
                    div()
                        .id("inbox-toast-close")
                        .p_1()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.primary_hover))
                        .child(Icon::new(IconName::Close).size_3p5())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.inbox.undo = None;
                            cx.notify();
                        })),
                ),
        ),
    )
}
