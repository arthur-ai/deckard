//! The agents view: what Deckard found, what needs attention, and one agent in detail.
//!
//! Looks and reads like the Compose viewer's page (`viewer/public/app.js`: `renderStats`,
//! `renderAttention`, `visibleAgents`, `renderAgents`, `renderDrawer`): the figures, then
//! what needs attention, then the list with its search and filters; a row opens the agent
//! in a dialog, and Govern on a row or in the dialog says what Arthur would do about it.

use chrono::{DateTime, Utc};
use deckard_store::{AgentStatus, AgentSummary, Attention, Overview};
use gpui_kit::component::{
    button::Button,
    input::Input,
    select::Select,
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::theme::{self, Tone, badge, card, palette};
use super::govern::{self, Govern};
use super::{DeckardView, Page};
use crate::fmt;

/// Which agents the list shows, by status: the viewer's Current / No longer reported / All.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    Current,
    Gone,
    All,
}

/// The list's search and filters.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub status: StatusFilter,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub query: String,
}

/// One row of the list, with what it sorts, shows and is searched by.
#[derive(Clone)]
pub struct Row {
    key: (String, String),
    order: usize,
    name: SharedString,
    is_new: bool,
    status: AgentStatus,
    kind: Option<SharedString>,
    where_: SharedString,
    where_sub: SharedString,
    runs_on: Option<SharedString>,
    platform: Option<SharedString>,
    source_id: String,
    source: SharedString,
    vendor: Option<SharedString>,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
    /// Lowercased: name, ID, kind, where, install path, source, runs on.
    haystack: String,
}

impl Row {
    fn shown_by(&self, f: &Filter) -> bool {
        let status = match f.status {
            StatusFilter::All => true,
            StatusFilter::Gone => self.status == AgentStatus::Gone,
            StatusFilter::Current => self.status != AgentStatus::Gone,
        };
        let q = f.query.trim().to_lowercase();
        status
            && f.kind.as_deref().is_none_or(|k| self.kind.as_deref() == Some(k))
            && f.source.as_deref().is_none_or(|s| self.source_id == s)
            && (q.is_empty() || self.haystack.contains(&q))
    }
}

pub struct AgentsTable {
    all: Vec<Row>,
    rows: Vec<Row>,
    columns: Vec<Column>,
    pub filter: Filter,
    sort: Option<(usize, ColumnSort)>,
    /// The window's view, for a row's Govern button.
    pub view: Option<WeakEntity<DeckardView>>,
}

impl Default for AgentsTable {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            rows: Vec::new(),
            columns: vec![
                Column::new("name", "Agent").width(px(200.)).sortable(),
                Column::new("kind", "Kind").width(px(155.)).sortable(),
                Column::new("where", "Where").width(px(285.)).sortable(),
                Column::new("runs_on", "Runs on").width(px(110.)).sortable(),
                Column::new("source", "Source").width(px(150.)).sortable(),
                Column::new("first_seen", "First seen").width(px(120.)).sortable(),
                Column::new("last_seen", "Last seen").width(px(120.)).sortable(),
                Column::new("govern", "").width(px(104.)).resizable(false),
            ],
            filter: Filter::default(),
            sort: None,
            view: None,
        }
    }
}

impl AgentsTable {
    pub fn rows(o: &Overview) -> Vec<Row> {
        o.agents
            .iter()
            .enumerate()
            .map(|(order, a)| {
                let f = a.facts();
                let source = a.source.name.clone().unwrap_or_else(|| a.source.id.clone());
                let haystack = [
                    Some(a.name.as_str()),
                    Some(a.external_id.as_str()),
                    f.kind.as_deref(),
                    Some(f.where_.as_str()),
                    Some(f.where_sub.as_str()),
                    f.install_path.as_deref(),
                    Some(source.as_str()),
                    f.runs_on.as_deref(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n")
                .to_lowercase();
                Row {
                    key: a.key(),
                    order,
                    name: a.name.clone().into(),
                    is_new: a.is_new && a.is_current(),
                    status: a.status,
                    kind: f.kind.clone().map(Into::into),
                    where_: f.where_.clone().into(),
                    where_sub: f.where_sub.clone().into(),
                    runs_on: f.runs_on_label().map(Into::into),
                    platform: f.platform.clone().map(Into::into),
                    source_id: a.source.id.clone(),
                    source: source.into(),
                    vendor: a.source.vendor.clone().map(Into::into),
                    first_seen: a.first_seen,
                    last_seen: a.last_seen,
                    haystack,
                }
            })
            .collect()
    }

    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.all = rows;
        self.apply();
    }

    pub fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.apply();
    }

    /// The rows the filter shows, in the order last asked for.
    fn apply(&mut self) {
        self.rows = self.all.iter().filter(|r| r.shown_by(&self.filter)).cloned().collect();
        if let Some((col, sort)) = self.sort {
            self.sort_rows(col, sort);
        }
    }

    /// Fit the columns to the width the list has, as the viewer's table fills its page.
    /// Whether they changed.
    pub fn fit(&mut self, width: Pixels) -> bool {
        let base = Self::default().columns;
        let total: f32 = base.iter().map(|c| f32::from(c.width)).sum();
        // Narrower than this, the list scrolls sideways instead of squeezing further.
        let scale = (f32::from(width) / total).max(0.78);
        let widths: Vec<Pixels> = base.iter().map(|c| px((f32::from(c.width) * scale).floor())).collect();
        if widths.iter().zip(&self.columns).all(|(w, c)| *w == c.width) {
            return false;
        }
        self.columns = base.into_iter().zip(widths).map(|(c, w)| c.width(w)).collect();
        true
    }

    pub fn shown(&self) -> usize {
        self.rows.len()
    }

    pub fn key_at(&self, ix: usize) -> Option<(String, String)> {
        self.rows.get(ix).map(|r| r.key.clone())
    }

    pub fn index_of(&self, key: &(String, String)) -> Option<usize> {
        self.rows.iter().position(|r| &r.key == key)
    }

    #[cfg(test)]
    pub fn names(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.name.to_string()).collect()
    }

    fn sort_rows(&mut self, col_ix: usize, sort: ColumnSort) {
        let key = |r: &Row| -> (String, i64) {
            let lower = |s: Option<&SharedString>| s.map(|k| k.to_lowercase()).unwrap_or_default();
            match col_ix {
                0 => (r.name.to_lowercase(), 0),
                1 => (lower(r.kind.as_ref()), 0),
                2 => (r.where_.to_lowercase(), 0),
                3 => (lower(r.runs_on.as_ref()), 0),
                4 => (r.source.to_lowercase(), 0),
                5 => (String::new(), r.first_seen.timestamp_millis()),
                _ => (String::new(), r.last_seen.timestamp_millis()),
            }
        };
        match sort {
            ColumnSort::Ascending => self.rows.sort_by(|a, b| key(a).cmp(&key(b)).then(a.order.cmp(&b.order))),
            ColumnSort::Descending => self.rows.sort_by(|a, b| key(b).cmp(&key(a)).then(a.order.cmp(&b.order))),
            ColumnSort::Default => self.rows.sort_by_key(|r| r.order),
        }
    }
}

/// A cell's main line, and the smaller grey one under it.
fn two_lines(main: impl IntoElement, sub: Option<SharedString>, cx: &App) -> Div {
    v_flex()
        .overflow_hidden()
        .gap(px(2.))
        .child(main)
        .when_some(sub.filter(|s| !s.is_empty()), |d, s| {
            d.child(div().truncate().text_size(px(12.)).text_color(cx.theme().muted_foreground).child(s))
        })
}

impl TableDelegate for AgentsTable {
    fn columns_count(&self, _: &App) -> usize {
        self.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let c = self.columns[col_ix].clone();
        match self.sort {
            Some((ix, sort)) if ix == col_ix => c.sort(sort),
            _ => c,
        }
    }

    fn render_th(&mut self, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        div()
            .w_full()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(self.columns[col_ix].name.clone())
    }

    fn perform_sort(&mut self, col_ix: usize, sort: ColumnSort, _: &mut Window, _: &mut Context<TableState<Self>>) {
        self.sort = Some((col_ix, sort));
        self.sort_rows(col_ix, sort);
    }

    fn render_tr(&mut self, row_ix: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> Stateful<Div> {
        div().id(("row", row_ix)).group("agent-row")
    }

    fn render_td(&mut self, row_ix: usize, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let r = &self.rows[row_ix];
        let now = Utc::now();
        let muted = cx.theme().muted_foreground;
        let gone = r.status == AgentStatus::Gone;
        let text = |s: SharedString| div().truncate().when(gone, |d| d.text_color(muted)).child(s);
        match col_ix {
            0 => h_flex()
                .gap(px(6.))
                .overflow_hidden()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(gone, |d| d.text_color(muted))
                        .child(r.name.clone()),
                )
                .when(gone, |d| d.child(badge("No longer reported", Tone::Plain, cx)))
                .when(r.status == AgentStatus::Unknown, |d| d.child(badge("Status unknown", Tone::Warn, cx)))
                .when(r.is_new, |d| d.child(badge("New", Tone::New, cx)))
                .into_any_element(),
            1 => match &r.kind {
                Some(k) => text(k.clone()).into_any_element(),
                None => div().text_color(muted).child("—").into_any_element(),
            },
            2 => two_lines(
                div().truncate().font_family(theme::mono(cx)).text_size(px(12.5)).child(r.where_.clone()),
                Some(r.where_sub.clone()),
                cx,
            )
            .into_any_element(),
            3 => two_lines(text(r.runs_on.clone().unwrap_or_else(|| "—".into())), r.platform.clone(), cx).into_any_element(),
            4 => two_lines(text(r.source.clone()), r.vendor.clone(), cx).into_any_element(),
            5 => text(fmt::ago(r.first_seen, now).into()).into_any_element(),
            6 => text(fmt::ago(r.last_seen, now).into()).into_any_element(),
            _ => {
                let view = self.view.clone();
                let name = r.name.to_string();
                h_flex()
                    .w_full()
                    .justify_end()
                    .opacity(0.)
                    .group_hover("agent-row", |s| s.opacity(1.))
                    .child(govern::button(("govern-row", row_ix), cx).on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if let Some(v) = view.as_ref().and_then(WeakEntity::upgrade) {
                            v.update(cx, |v, cx| v.open_govern(Govern::agent(name.clone(), "agents-row"), cx));
                        }
                    }))
                    .into_any_element()
            }
        }
    }
}

// ---------------------------------------------------------------- the figures and attention

fn stat(id: &'static str, value: String, label: String, tone: Option<Hsla>, cx: &App) -> Stateful<Div> {
    card(cx)
        .id(id)
        .flex_1()
        .min_w(px(150.))
        .px_4()
        .py(px(14.))
        .child(
            theme::heading(value, 40.).text_color(tone.unwrap_or(cx.theme().foreground)),
        )
        .child(div().text_size(px(12.5)).text_color(cx.theme().muted_foreground).child(label))
}

/// The figures across the top: the viewer's `renderStats`.
pub fn stats(view: &DeckardView, cx: &App) -> Option<Stateful<Div>> {
    let o = view.overview.as_ref()?;
    let s = o.stats();
    let p = palette(cx);
    let sources = super::configured_ids(cx).len().max(s.sources);
    let sources_stat = if s.failing_sources > 0 {
        stat("stat-sources", format!("{} of {sources}", s.failing_sources), "sources failing".into(), Some(p.bad), cx)
    } else {
        let label = match sources {
            0 => "sources scanned yet",
            1 => "source, scanning fine",
            _ => "sources, all scanning fine",
        };
        stat("stat-sources", sources.to_string(), label.into(), None, cx)
    };
    Some(
        h_flex()
            .id("stats")
            .items_stretch()
            .gap_3()
            .child(stat(
                "stat-current",
                s.current.to_string(),
                if s.current == 1 { "AI agent found".into() } else { "AI agents found".into() },
                None,
                cx,
            ))
            .child(stat("stat-new", s.new.to_string(), "new in the last 7 days".into(), (s.new > 0).then_some(p.new), cx))
            .child(stat("stat-gone", s.gone.to_string(), "no longer reported".into(), None, cx))
            .child(sources_stat)
            .children(s.unreadable_machines.map(|n| {
                stat(
                    "stat-unreadable",
                    n.to_string(),
                    if n == 1 { "machine Deckard can't read".into() } else { "machines Deckard can't read".into() },
                    (n > 0).then_some(p.warn),
                    cx,
                )
            })),
    )
}

/// What a link in "Needs attention" does.
type Go = Box<dyn Fn(&mut DeckardView, &mut Window, &mut Context<DeckardView>)>;

fn attention_line(ix: usize, item: &Attention, o: &Overview, now: DateTime<Utc>, cx: &mut Context<DeckardView>) -> Option<Stateful<Div>> {
    let muted = cx.theme().muted_foreground;
    let link = |id: SharedString, label: String, cx: &mut Context<DeckardView>, go: Go| {
        div()
            .id(id)
            .text_color(cx.theme().primary)
            .cursor_pointer()
            .underline()
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| go(this, window, cx)))
    };
    let to_sources = || -> Go {
        Box::new(|this, window, cx| this.set_tab(Page::Sources, window, cx))
    };
    let id = |s: &str| SharedString::from(format!("attention-{ix}-{s}"));
    let (tone, label, what): (Tone, &str, Div) = match item {
        Attention::LocalScanFailed { error, at } => (
            Tone::Bad,
            "Scan failed",
            div().child(format!("This computer's latest scan ({}) failed: {error}", fmt::ago(*at, now))),
        ),
        Attention::LocalBlindSpots { blind_spots } => (
            Tone::Warn,
            "Blind spots",
            div().child(format!(
                "The scan couldn't look at: {}",
                blind_spots.iter().map(|(k, v)| format!("{k} ({v})")).collect::<Vec<_>>().join(", ")
            )),
        ),
        Attention::ScanFailing { source, error_code, error, at } => (
            Tone::Bad,
            "Scan failing",
            h_flex()
                .flex_wrap()
                .child(link(id("source"), source.clone(), cx, to_sources()))
                .child(format!(
                    ": {}{}",
                    error_code.as_deref().unwrap_or("error"),
                    error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default()
                ))
                .child(div().text_color(muted).child(format!(" · {}", fmt::ago(*at, now)))),
        ),
        Attention::ScopesRefused { source, scopes } => (
            Tone::Warn,
            "Scopes refused",
            h_flex().flex_wrap().child(link(id("source"), source.clone(), cx, to_sources())).child(format!(
                ": {} it couldn't read, so their agents are invisible",
                fmt::plural(*scopes, "scope", "scopes")
            )),
        ),
        Attention::MachinesUnreadable { source, machines } => (
            Tone::Warn,
            "Machines unreadable",
            h_flex()
                .flex_wrap()
                .child(link(id("source"), source.clone(), cx, to_sources()))
                .child(format!(": {} the scan couldn't read", fmt::plural(*machines as usize, "machine", "machines"))),
        ),
        Attention::NotDelivered { source, records } => (
            Tone::Warn,
            "Not delivered",
            h_flex()
                .flex_wrap()
                .child(link(id("source"), source.clone(), cx, to_sources()))
                .child(format!(": {} the destination refused", fmt::plural(*records as usize, "agent", "agents"))),
        ),
        Attention::NewAgent { agent } => {
            let a = o.agents.get(*agent)?;
            let f = a.facts();
            let key = a.key();
            (
                Tone::New,
                "New agent",
                h_flex()
                    .flex_wrap()
                    .child(link(
                        id("agent"),
                        a.name.clone(),
                        cx,
                        Box::new(move |this, window, cx| this.open_agent(key.clone(), window, cx)),
                    ))
                    .when(!f.where_.is_empty(), |d| d.child(format!(" at {}", f.where_)))
                    .child(div().text_color(muted).child(format!(" · first seen {}", fmt::ago(a.first_seen, now)))),
            )
        }
        Attention::MoreNew { count } => {
            (Tone::New, "New agents", div().text_color(muted).child(format!("and {count} more in the last 7 days")))
        }
    };
    Some(
        h_flex()
            .id(id("line"))
            .gap(px(10.))
            .items_start()
            .py(px(6.))
            .when(ix > 0, |d| d.border_t_1().border_color(cx.theme().border))
            .child(badge(label.to_string(), tone, cx))
            .child(what.flex_1().min_w_0().text_sm()),
    )
}

/// "Needs attention": the viewer's `renderAttention`.
/// How many items "Needs attention" shows before "Show more".
const ATTENTION_SHOWN: usize = 3;

/// Of `total` items, how many "Needs attention" shows, and its toggle's label if it has one.
fn fold(total: usize, open: bool) -> (usize, Option<String>) {
    let hidden = total.saturating_sub(ATTENTION_SHOWN);
    match (hidden, open) {
        (0, _) => (total, None),
        (_, true) => (total, Some("Show fewer".into())),
        (n, false) => (ATTENTION_SHOWN, Some(format!("Show {n} more"))),
    }
}

pub fn attention(view: &DeckardView, cx: &mut Context<DeckardView>) -> Option<Stateful<Div>> {
    let o = view.overview.clone()?;
    let items = o.attention(view.last_local.as_ref());
    if items.is_empty() {
        return None;
    }
    let now = Utc::now();
    let mut lines: Vec<_> = items.iter().enumerate().filter_map(|(ix, a)| attention_line(ix, a, &o, now, cx)).collect();
    let total = lines.len();
    let (shown, toggle) = fold(total, view.attention_open);
    lines.truncate(shown);
    let toggle = toggle.map(|label| {
        div()
            .id("attention-toggle")
            .mt_1()
            .text_sm()
            .text_color(cx.theme().primary)
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(label)
            .on_click(cx.listener(|this, _, _, cx| {
                this.attention_open = !this.attention_open;
                cx.notify();
            }))
    });
    Some(
        card(cx)
            .id("attention")
            .px_4()
            .py_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .mb_2()
                    .child(theme::heading("Needs attention", 22.))
                    .when(total > ATTENTION_SHOWN, |h| h.child(badge(total.to_string(), Tone::Plain, cx))),
            )
            .children(lines)
            .children(toggle),
    )
}

// ---------------------------------------------------------------- the list

fn segment(id: &'static str, label: &'static str, which: StatusFilter, view: &DeckardView, first: bool, cx: &mut Context<DeckardView>) -> Stateful<Div> {
    let on = view.table.read(cx).delegate().filter.status == which;
    let p = palette(cx);
    div()
        .id(id)
        .px_3()
        .h_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .when(!first, |d| d.border_l_1().border_color(cx.theme().border))
        .when(on, |d| d.bg(p.accent_soft).text_color(cx.theme().primary).font_weight(FontWeight::SEMIBOLD))
        .when(!on, |d| d.hover(|s| s.bg(p.surface_2)))
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| this.set_status_filter(which, cx)))
}

fn toolbar(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let p = palette(cx);
    h_flex()
        .id("agents-toolbar")
        .gap_2()
        .flex_wrap()
        .child(div().flex_1().min_w(px(240.)).child(Input::new(&view.search).cleanable(true).bg(p.surface)))
        .child(
            h_flex()
                .id("status-filter")
                .h(px(32.))
                .flex_none()
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(p.surface)
                .overflow_hidden()
                .text_sm()
                .child(segment("status-current", "Current", StatusFilter::Current, view, true, cx))
                .child(segment("status-gone", "No longer reported", StatusFilter::Gone, view, false, cx))
                .child(segment("status-all", "All", StatusFilter::All, view, false, cx)),
        )
        .child(div().w(px(160.)).child(Select::new(&view.kind_filter).bg(p.surface)))
        .child(div().w(px(180.)).child(Select::new(&view.source_filter).bg(p.surface)))
}

/// Hand vertical scrolls over the list to the page. The list's own scroller takes every
/// vertical scroll over it once it thinks it has anything to scroll (even a pixel), and then
/// keeps it at its end, so a swipe down the page stuck when it reached the list. This acts
/// first, as it is painted before the list; sideways scrolls still go to the list, for its
/// columns in a narrow window.
fn scroll_page_over_list(page: ScrollHandle, view: EntityId) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let delta = e.delta.pixel_delta(window.line_height());
                if delta.y.abs() < delta.x.abs() {
                    return;
                }
                let mut offset = page.offset();
                let max = page.max_offset();
                offset.y = (offset.y + delta.y).clamp(-max.y, px(0.));
                if offset != page.offset() {
                    page.set_offset(offset);
                    cx.notify(view);
                }
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .size_full()
}

const LIST_ROW: Pixels = px(58.);
const LIST_HEADER: Pixels = px(38.);

pub fn view(view: &mut DeckardView, window: &mut Window, cx: &mut Context<DeckardView>) -> impl IntoElement {
    view.sync_filter_choices(window, cx);
    // The page's column is at most 1280 wide, less its padding and the card's border.
    let width = window.viewport_size().width.min(px(1280.)) - px(48. + 2.);
    view.table.update(cx, |t, cx| {
        if t.delegate_mut().fit(width) {
            t.refresh(cx);
        }
    });
    let Some(o) = view.overview.clone() else {
        return v_flex().size_full().into_any_element();
    };
    let shown = view.table.read(cx).delegate().shown();
    let list = if shown == 0 {
        let text = if !o.agents.is_empty() {
            "No agents match these filters."
        } else if view.scanning.is_some() {
            "Scanning…"
        } else if view.last_local.is_none() {
            "This computer hasn't been scanned yet. Refresh to see its AI agents."
        } else {
            "Deckard's scans haven't found any AI agents yet."
        };
        div()
            .id("agents-empty")
            .py_10()
            .flex()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    } else {
        card(cx)
            .id("agents-list")
            // Every row's height, plus its border and a little slack, so the list never
            // scrolls by itself: the page does.
            .h(LIST_HEADER + LIST_ROW * shown as f32 + px(4.))
            .relative()
            .overflow_hidden()
            .child(scroll_page_over_list(view.page_scroll.clone(), cx.entity_id()))
            .child(
                DataTable::new(&view.table)
                    .stripe(false)
                    .bordered(false)
                    // Only sideways, for a narrow window: the page scrolls it down.
                    .scrollbar_visible(false, true)
                    .with_size(gpui_kit::component::Size::Size(LIST_ROW))
                    .header_row_height(LIST_HEADER),
            )
            .into_any_element()
    };
    v_flex().w_full().gap_3().child(toolbar(view, cx)).child(list).into_any_element()
}

// ---------------------------------------------------------------- the drawer

fn kv(rows: Vec<(&'static str, Option<String>)>, mono: &[&str], cx: &App) -> Div {
    v_flex().gap(px(6.)).children(rows.into_iter().filter_map(|(k, v)| v.filter(|v| !v.is_empty()).map(|v| (k, v))).map(|(k, v)| {
        h_flex()
            .gap_3()
            .items_start()
            .child(div().w(px(140.)).flex_none().text_size(px(12.5)).text_color(cx.theme().muted_foreground).child(k))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(mono.contains(&k), |d| d.font_family(theme::mono(cx)).text_size(px(12.5)))
                    .child(v),
            )
    }))
}

fn section(title: &str, body: impl IntoElement) -> Div {
    v_flex().gap_2().child(theme::heading(title.to_string(), 20.)).child(body)
}

fn detail(a: &AgentSummary, json_open: bool, now: DateTime<Utc>, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let f = a.facts();
    let join = |v: &[String]| (!v.is_empty()).then(|| v.join(", "));
    let raw = serde_json::to_string_pretty(&a.agent).unwrap_or_default();
    let copy = raw.clone();
    let p = palette(cx);

    let occurrences = (!f.occurrences.is_empty()).then(|| {
        section(
            "Found as",
            v_flex().gap_1().children(f.occurrences.iter().map(|o| {
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().w(px(90.)).flex_none().child(o.kind.clone().unwrap_or_else(|| "—".into())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(theme::mono(cx))
                            .text_size(px(12.5))
                            .child(o.path.as_deref().map(deckard_store::tilde).unwrap_or_else(|| "—".into())),
                    )
                    .child(div().w(px(80.)).flex_none().child(o.version.clone().unwrap_or_else(|| "—".into())))
            })),
        )
    });

    v_flex()
        .id("agent-detail")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(22.))
        .pt_4()
        .pb_6()
        .gap_5()
        .child(section(
            "Where it is",
            kv(
                vec![
                    ("Install path", f.install_path.clone()),
                    ("Host", f.host.clone()),
                    ("Host group", f.host_group.clone()),
                    ("OS", f.os_version.clone()),
                    ("Platform", f.platform.clone()),
                    ("Assigned user", f.assigned_user.clone()),
                    ("Account / project", f.account.clone()),
                    ("Scope", f.scope.clone()),
                    ("Resource", f.resource.clone()),
                    ("Resource kind", f.resource_kind.clone()),
                ],
                &["Install path", "Resource"],
                cx,
            ),
        ))
        .child(section(
            "What it is",
            kv(
                vec![
                    ("Kind", f.kind.clone()),
                    ("Version", f.version.clone()),
                    ("Previous version", f.previous_version.clone()),
                    ("Permissions", join(&f.permissions)),
                    ("Services", join(&f.services)),
                    ("External ID", Some(a.external_id.clone())),
                ],
                &["External ID"],
                cx,
            ),
        ))
        .children(occurrences)
        .child(section(
            "Seen",
            v_flex()
                .gap_2()
                .child(kv(
                    vec![
                        ("First seen", Some(format!("{} · {}", fmt::ago(a.first_seen, now), fmt::exact(a.first_seen)))),
                        ("Last seen", Some(format!("{} · {}", fmt::ago(a.last_seen, now), fmt::exact(a.last_seen)))),
                        (
                            "Source last saw it",
                            f.source_last_seen.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| {
                                let t = t.with_timezone(&Utc);
                                format!("{} · {}", fmt::ago(t, now), fmt::exact(t))
                            }),
                        ),
                        (
                            "Source",
                            Some(
                                [a.source.name.clone(), a.source.vendor.clone(), a.source.config_name.clone()]
                                    .into_iter()
                                    .flatten()
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            ),
                        ),
                    ],
                    &[],
                    cx,
                ))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Reported in {}. Deckard calls it gone once its source stops reporting it.",
                            fmt::plural(a.sightings as usize, "scan", "scans")
                        )),
                ),
        ))
        .child(
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            h_flex()
                                .id("toggle-json")
                                .gap_1()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(Icon::new(if json_open { IconName::ChevronDown } else { IconName::ChevronRight }).size_3p5())
                                .child("Everything the source reported")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.json_open = !this.json_open;
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("copy-json")
                                .outline()
                                .small()
                                .label("Copy JSON")
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                        ),
                )
                .when(json_open, |c| {
                    c.child(
                        div()
                            .id("agent-json")
                            .p_3()
                            .rounded(px(8.))
                            .bg(p.surface_2)
                            .font_family(theme::mono(cx))
                            .text_size(px(12.))
                            .child(raw),
                    )
                }),
        )
}

/// The selected agent, in a drawer over the right of the window: the viewer's `renderDrawer`.
/// One agent, in a dialog over the list.
pub fn drawer(view: &DeckardView, cx: &mut Context<DeckardView>) -> Option<Stateful<Div>> {
    let o = view.overview.as_ref()?;
    let a = view.selected.as_ref().and_then(|k| o.agents.iter().find(|a| &a.key() == k))?.clone();
    let now = Utc::now();
    let f = a.facts();

    let mut badges = h_flex().gap(px(6.)).flex_wrap().mt(px(6.));
    match a.status {
        AgentStatus::Gone => badges = badges.child(badge("No longer reported", Tone::Plain, cx)),
        AgentStatus::Unknown => badges = badges.child(badge("Status unknown", Tone::Warn, cx)),
        AgentStatus::Current => {}
    }
    if a.is_new && a.is_current() {
        badges = badges.child(badge("New", Tone::New, cx));
    }
    if let Some(k) = &f.kind {
        badges = badges.child(badge(k.clone(), Tone::Accent, cx));
    }
    if let Some(r) = f.runs_on_label() {
        badges = badges.child(badge(r, Tone::Plain, cx));
    }

    let name = a.name.clone();
    let actions = h_flex()
        .gap_2()
        .child(govern::button("govern-agent", cx).on_click(cx.listener(move |this, _, _, cx| {
            this.open_govern(Govern::agent(name.clone(), "agent-detail"), cx)
        })))
        .child(
            Button::new("drawer-close")
                .outline()
                .small()
                .icon(IconName::Close)
                .tooltip("Close (Esc)")
                .on_click(cx.listener(|this, _, window, cx| this.close_agent(window, cx))),
        );
    let card = theme::dialog_card(680., cx)
        .id("drawer")
        .max_h(px(760.))
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .px(px(22.))
                .pt(px(20.))
                .pb(px(14.))
                .border_b_1()
                .border_color(cx.theme().table_row_border)
                .child(
                    v_flex()
                        .min_w_0()
                        .child(theme::heading(a.name.clone(), 28.).id("detail-name"))
                        .child(badges),
                )
                .child(actions),
        )
        .child(detail(&a, view.json_open, now, cx));
    let scrim = theme::scrim("drawer-scrim", cx).on_click(cx.listener(|this, _, window, cx| this.close_agent(window, cx)));
    Some(theme::centred("drawer-layer", scrim, card))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn attention_folds_past_three_items() {
        assert_eq!(fold(2, false), (2, None));
        assert_eq!(fold(3, false), (3, None));
        assert_eq!(fold(7, false), (3, Some("Show 4 more".into())));
        assert_eq!(fold(7, true), (7, Some("Show fewer".into())));
    }
}
