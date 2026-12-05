//! The agents view: what Deckard found, what needs attention, and one agent in detail.
//!
//! Carries the information the Compose viewer's page shows (`viewer/public/app.js`:
//! `renderStats`, `renderAttention`, `renderAgents`, `renderDrawer`), laid out for a
//! window: the list on the left, the selected agent on the right.

use chrono::{DateTime, Utc};
use deckard_store::{AgentStatus, AgentSummary, Attention, Overview};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableState},
    tag::Tag,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::DeckardView;
use crate::fmt;

/// One row of the list, with what it sorts and shows.
#[derive(Clone)]
pub struct Row {
    key: (String, String),
    order: usize,
    name: SharedString,
    is_new: bool,
    status: AgentStatus,
    kind: Option<SharedString>,
    where_: SharedString,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
}

pub struct AgentsTable {
    rows: Vec<Row>,
    columns: Vec<Column>,
}

impl Default for AgentsTable {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            columns: vec![
                Column::new("name", "Name").width(px(250.)).sortable(),
                Column::new("kind", "Kind").width(px(150.)).sortable(),
                Column::new("where", "Where").width(px(260.)).sortable(),
                Column::new("first_seen", "First seen").width(px(110.)).sortable(),
                Column::new("last_seen", "Last seen").width(px(110.)).sortable(),
                Column::new("status", "Still reported").width(px(130.)).sortable(),
            ],
        }
    }
}

fn status_label(s: AgentStatus) -> &'static str {
    match s {
        AgentStatus::Current => "Yes",
        AgentStatus::Gone => "No longer reported",
        AgentStatus::Unknown => "Unknown",
    }
}

impl AgentsTable {
    pub fn rows(o: &Overview) -> Vec<Row> {
        o.agents
            .iter()
            .enumerate()
            .map(|(order, a)| {
                let f = a.facts();
                Row {
                    key: a.key(),
                    order,
                    name: a.name.clone().into(),
                    is_new: a.is_new && a.is_current(),
                    status: a.status,
                    kind: f.kind.map(Into::into),
                    where_: f.where_.into(),
                    first_seen: a.first_seen,
                    last_seen: a.last_seen,
                }
            })
            .collect()
    }

    pub fn set_rows(&mut self, rows: Vec<Row>) {
        self.rows = rows;
    }

    pub fn key_at(&self, ix: usize) -> Option<(String, String)> {
        self.rows.get(ix).map(|r| r.key.clone())
    }

    #[cfg(test)]
    pub fn names(&self) -> Vec<String> {
        self.rows.iter().map(|r| r.name.to_string()).collect()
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

    fn perform_sort(&mut self, col_ix: usize, sort: ColumnSort, _: &mut Window, _: &mut Context<TableState<Self>>) {
        let key = |r: &Row| -> (String, i64) {
            match col_ix {
                0 => (r.name.to_lowercase(), 0),
                1 => (r.kind.as_ref().map(|k| k.to_lowercase()).unwrap_or_default(), 0),
                2 => (r.where_.to_lowercase(), 0),
                3 => (String::new(), r.first_seen.timestamp_millis()),
                4 => (String::new(), r.last_seen.timestamp_millis()),
                _ => (status_label(r.status).into(), 0),
            }
        };
        match sort {
            ColumnSort::Ascending => self.rows.sort_by(|a, b| key(a).cmp(&key(b)).then(a.order.cmp(&b.order))),
            ColumnSort::Descending => self.rows.sort_by(|a, b| key(b).cmp(&key(a)).then(a.order.cmp(&b.order))),
            ColumnSort::Default => self.rows.sort_by_key(|r| r.order),
        }
    }

    fn render_td(&mut self, row_ix: usize, col_ix: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let r = &self.rows[row_ix];
        let now = Utc::now();
        let muted = cx.theme().muted_foreground;
        let gone = r.status == AgentStatus::Gone;
        match col_ix {
            0 => h_flex()
                .gap_2()
                .overflow_hidden()
                .child(div().truncate().when(gone, |d| d.text_color(muted)).child(r.name.clone()))
                .when(r.is_new, |d| d.child(Tag::info().small().child("New")))
                .into_any_element(),
            1 => match &r.kind {
                Some(k) => div().truncate().child(k.clone()).into_any_element(),
                None => div().text_color(muted).child("—").into_any_element(),
            },
            2 => div().truncate().font_family("monospace").text_sm().child(r.where_.clone()).into_any_element(),
            3 => div().child(fmt::ago(r.first_seen, now)).into_any_element(),
            4 => div().child(fmt::ago(r.last_seen, now)).into_any_element(),
            _ => match r.status {
                AgentStatus::Current => div().child("Yes").into_any_element(),
                AgentStatus::Gone => Tag::secondary().small().child("No longer reported").into_any_element(),
                AgentStatus::Unknown => Tag::warning().small().child("Unknown").into_any_element(),
            },
        }
    }
}

fn stat(value: String, label: String, tone: Option<Hsla>, cx: &App) -> Div {
    v_flex()
        .px_4()
        .py_3()
        .min_w(px(150.))
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone.unwrap_or(cx.theme().foreground))
                .child(value),
        )
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(label))
}

fn header(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let scanning = view.scanning;
    h_flex()
        .px_5()
        .py_3()
        .gap_3()
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .size(px(26.))
                .rounded_md()
                .bg(cx.theme().primary)
                .text_color(cx.theme().primary_foreground)
                .flex()
                .items_center()
                .justify_center()
                .font_weight(FontWeight::BOLD)
                .child("D"),
        )
        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Deckard"))
        .child(div().text_sm().text_color(cx.theme().muted_foreground).child("AI agents on this computer"))
        .child(div().flex_1())
        .children(scanning.map(|s| {
            div()
                .id("scan-progress")
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Scanning… {} s", s.elapsed().as_secs()))
        }))
        .child(
            Button::new("scan-now")
                .primary()
                .label(if scanning.is_some() { "Scanning…" } else { "Scan now" })
                .loading(scanning.is_some())
                .disabled(scanning.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.start_scan(window, cx))),
        )
}

fn attention_line(item: &Attention, o: &Overview, now: DateTime<Utc>, cx: &App) -> Option<Div> {
    let badge = |t: Tag, label: &str| t.small().child(label.to_string());
    let (tag, text) = match item {
        Attention::LocalScanFailed { error, at } => (
            badge(Tag::danger(), "Scan failed"),
            format!("This computer's latest scan ({}) failed: {error}", fmt::ago(*at, now)),
        ),
        Attention::LocalBlindSpots { blind_spots } => (
            badge(Tag::warning(), "Blind spots"),
            format!(
                "The scan couldn't look at: {}",
                blind_spots.iter().map(|(k, v)| format!("{k} ({v})")).collect::<Vec<_>>().join(", ")
            ),
        ),
        Attention::ScanFailing { source, error_code, error, at } => (
            badge(Tag::danger(), "Scan failing"),
            format!(
                "{source}: {}{} · {}",
                error_code.as_deref().unwrap_or("error"),
                error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default(),
                fmt::ago(*at, now)
            ),
        ),
        Attention::ScopesRefused { source, scopes } => (
            badge(Tag::warning(), "Scopes refused"),
            format!("{source}: {} it couldn't read, so their agents are invisible", fmt::plural(*scopes, "scope", "scopes")),
        ),
        Attention::MachinesUnreadable { source, machines } => (
            badge(Tag::warning(), "Machines unreadable"),
            format!("{source}: {} the scan couldn't read", fmt::plural(*machines as usize, "machine", "machines")),
        ),
        Attention::NotDelivered { source, records } => (
            badge(Tag::warning(), "Not delivered"),
            format!("{source}: {} the destination refused", fmt::plural(*records as usize, "agent", "agents")),
        ),
        Attention::NewAgent { agent } => {
            let a = o.agents.get(*agent)?;
            let f = a.facts();
            (
                badge(Tag::info(), "New agent"),
                format!("{} at {} · first seen {}", a.name, f.where_, fmt::ago(a.first_seen, now)),
            )
        }
        Attention::MoreNew { count } => (badge(Tag::info(), "New agents"), format!("and {count} more in the last 7 days")),
    };
    Some(h_flex().gap_2().items_center().child(tag).child(div().text_sm().child(text)).text_color(cx.theme().foreground))
}

fn status_bar(view: &DeckardView, now: DateTime<Utc>, cx: &App) -> impl IntoElement {
    let text = match &view.last_local {
        None => "This computer hasn't been scanned yet.".to_string(),
        Some(l) => {
            let mut parts = vec![format!("Last scan {} ({})", fmt::ago(l.finished_at, now), fmt::exact(l.finished_at))];
            parts.push(match (&l.error, l.state.as_str()) {
                (Some(_), _) => "failed".into(),
                (None, "ok") => "succeeded".into(),
                (None, s) => s.to_string(),
            });
            if let Some(d) = view.last_elapsed {
                parts.push(format!("took {}", fmt::duration(d)));
            } else {
                let d = (l.finished_at - l.started_at).to_std().unwrap_or_default();
                parts.push(format!("took {}", fmt::duration(d)));
            }
            if let Some(n) = l.rows {
                parts.push(format!("{n} items read"));
            }
            if l.error.is_none() {
                parts.push(if l.blind_spots.is_empty() {
                    "no blind spots".into()
                } else {
                    format!(
                        "blind spots: {}",
                        l.blind_spots.iter().map(|(k, v)| format!("{k} ({v})")).collect::<Vec<_>>().join(", ")
                    )
                });
            }
            parts.join(" · ")
        }
    };
    let text = match &view.scan_error {
        Some(e) if view.last_local.as_ref().is_none_or(|l| l.error.is_none()) => format!("{text} · {e}"),
        _ => text,
    };
    h_flex()
        .id("status-bar")
        .px_5()
        .py_2()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn kv(rows: Vec<(&'static str, Option<String>)>, mono: &[&str], cx: &App) -> Div {
    v_flex().gap_1().children(rows.into_iter().filter_map(|(k, v)| v.filter(|v| !v.is_empty()).map(|v| (k, v))).map(|(k, v)| {
        h_flex()
            .gap_3()
            .items_start()
            .child(div().w(px(130.)).flex_none().text_sm().text_color(cx.theme().muted_foreground).child(k))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .when(mono.contains(&k), |d| d.font_family("monospace"))
                    .child(v),
            )
    }))
}

fn section(title: &str, body: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(title.to_uppercase()))
        .child(body)
}

fn detail(a: &AgentSummary, sightings: Option<u64>, now: DateTime<Utc>, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let f = a.facts();
    let join = |v: &[String]| (!v.is_empty()).then(|| v.join(", "));
    let raw = serde_json::to_string_pretty(&a.agent).unwrap_or_default();
    let copy = raw.clone();

    let mut tags = h_flex().gap_2().flex_wrap();
    match a.status {
        AgentStatus::Gone => tags = tags.child(Tag::secondary().small().child("No longer reported")),
        AgentStatus::Unknown => tags = tags.child(Tag::warning().small().child("Status unknown")),
        AgentStatus::Current => {}
    }
    if a.is_new && a.is_current() {
        tags = tags.child(Tag::info().small().child("New"));
    }
    if let Some(k) = &f.kind {
        tags = tags.child(Tag::primary().small().outline().child(k.clone()));
    }
    if let Some(r) = f.runs_on_label() {
        tags = tags.child(Tag::secondary().small().child(r));
    }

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
                            .font_family("monospace")
                            .child(o.path.as_deref().map(deckard_store::tilde).unwrap_or_else(|| "—".into())),
                    )
                    .child(div().w(px(80.)).flex_none().child(o.version.clone().unwrap_or_else(|| "—".into())))
            })),
            cx,
        )
    });

    v_flex()
        .id("agent-detail")
        .size_full()
        .overflow_y_scroll()
        .p_5()
        .gap_5()
        .child(v_flex().gap_2().child(div().id("detail-name").text_xl().font_weight(FontWeight::SEMIBOLD).child(a.name.clone())).child(tags))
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
            cx,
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
            cx,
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
                        .child(format!("Reported in {}.", fmt::plural(sightings.unwrap_or(a.sightings) as usize, "scan", "scans"))),
                ),
            cx,
        ))
        .child(section(
            "Everything the source reported",
            v_flex()
                .gap_2()
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .font_family("monospace")
                        .text_xs()
                        .child(raw),
                )
                .child(
                    h_flex().child(
                        Button::new("copy-json")
                            .outline()
                            .small()
                            .label("Copy JSON")
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                    ),
                ),
            cx,
        ))
}

pub fn view(view: &mut DeckardView, _window: &mut Window, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let now = Utc::now();
    let Some(o) = view.overview.clone() else {
        return v_flex().size_full().child(header(view, cx)).into_any_element();
    };
    let stats = o.stats();
    let attention = o.attention(view.last_local.as_ref());

    let stats_row = h_flex()
        .id("stats")
        .px_5()
        .pt_4()
        .gap_3()
        .child(stat(stats.current.to_string(), if stats.current == 1 { "AI agent found".into() } else { "AI agents found".into() }, None, cx))
        .child(stat(stats.new.to_string(), "new in the last 7 days".into(), (stats.new > 0).then(|| cx.theme().info), cx))
        .child(stat(stats.gone.to_string(), "no longer reported".into(), None, cx));

    let attention_box = (!attention.is_empty()).then(|| {
        v_flex()
            .id("attention")
            .mx_5()
            .mt_4()
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().warning)
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Needs attention"))
            .children(attention.iter().filter_map(|a| attention_line(a, &o, now, cx)))
    });

    let list = if o.agents.is_empty() {
        let text = if view.last_local.is_none() && view.scanning.is_none() {
            "This computer hasn't been scanned yet. Scan now to see its AI agents."
        } else if view.scanning.is_some() {
            "Scanning…"
        } else {
            "Deckard's scan didn't find any AI agents on this computer."
        };
        div()
            .id("agents-empty")
            .flex_1()
            .p_8()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    } else {
        div()
            .id("agents-list")
            .flex_1()
            .min_w_0()
            .h_full()
            .child(DataTable::new(&view.table).stripe(true).bordered(true))
            .into_any_element()
    };

    let selected = view
        .selected
        .as_ref()
        .and_then(|k| o.agents.iter().find(|a| &a.key() == k))
        .cloned();
    let pane = selected.map(|a| {
        div()
            .w(px(440.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(detail(&a, None, now, cx))
    });

    v_flex()
        .size_full()
        .child(header(view, cx))
        .child(stats_row)
        .children(attention_box)
        .child(h_flex().flex_1().min_h_0().mt_4().px_5().pb_4().gap_0().child(list).children(pane))
        .child(status_bar(view, now, cx))
        .into_any_element()
}
