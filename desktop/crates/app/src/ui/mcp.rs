//! The MCP servers the sources reported: what they are, how they're reached, which agents
//! use them, and one in detail. A record says only what its source knows: a field it
//! leaves out shows as a dash, not a guess.

use chrono::Utc;
use deckard_store::{AgentStatus, McpServerSummary, Overview};
use gpui_kit::component::{
    button::Button,
    input::Input,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::govern::{self, Govern};
use super::theme::{self, Tone, badge, card, palette};
use super::{DeckardView, Page};
use crate::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    All,
    Local,
    Remote,
}

/// The MCP tab's own state on the window.
#[derive(Default)]
pub struct State {
    pub transport: Transport,
    pub selected: Option<(String, String)>,
    pub json_open: bool,
}

fn transport_pill(m: &McpServerSummary, cx: &App) -> Div {
    match m.transport().as_deref() {
        Some("stdio") => badge("stdio", Tone::Plain, cx),
        Some("sse") => badge("SSE", Tone::Accent, cx),
        Some(t) if t.contains("http") => badge("HTTP", Tone::New, cx),
        Some(t) => badge(t.to_string(), Tone::Plain, cx),
        None if m.is_remote() => badge("Remote", Tone::New, cx),
        None => div().text_color(cx.theme().muted_foreground).child("—"),
    }
}

/// The names of the agents that use `m`, as its source reported them.
fn agent_names(m: &McpServerSummary, o: &Overview) -> Vec<(String, Option<(String, String)>)> {
    m.used_by()
        .into_iter()
        .map(|id| match o.agents.iter().find(|a| a.source.id == m.source.id && a.external_id == id) {
            Some(a) => (a.name.clone(), Some(a.key())),
            None => (id, None),
        })
        .collect()
}

fn matches(m: &McpServerSummary, query: &str, transport: Transport) -> bool {
    let t_ok = match transport {
        Transport::All => true,
        Transport::Remote => m.is_remote(),
        Transport::Local => !m.is_remote(),
    };
    let q = query.trim().to_lowercase();
    let hay = [Some(m.name.clone()), m.target(), m.source.name.clone(), Some(m.external_id.clone()), m.runs_on()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    t_ok && (q.is_empty() || hay.contains(&q))
}

impl DeckardView {
    pub(crate) fn open_mcp(&mut self, key: (String, String), window: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Page::Mcp, window, cx);
        self.mcp.selected = Some(key);
        cx.notify();
    }

    pub(crate) fn close_mcp(&mut self, cx: &mut Context<Self>) {
        self.mcp.selected = None;
        cx.notify();
    }
}

fn stat(id: &'static str, value: usize, label: &str, tone: Option<Hsla>, cx: &App) -> Stateful<Div> {
    card(cx)
        .id(id)
        .flex_1()
        .min_w(px(150.))
        .px_4()
        .py(px(14.))
        .child(theme::heading(value.to_string(), 38.).text_color(tone.unwrap_or(cx.theme().foreground)))
        .child(div().text_size(px(12.5)).text_color(cx.theme().muted_foreground).child(label.to_string()))
}

fn segment(id: &'static str, label: &'static str, which: Transport, view: &DeckardView, first: bool, cx: &mut Context<DeckardView>) -> Stateful<Div> {
    let on = view.mcp.transport == which;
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
        .on_click(cx.listener(move |this, _, _, cx| {
            this.mcp.transport = which;
            cx.notify();
        }))
}

const COLS: [(&str, f32); 7] =
    [("Server", 2.2), ("Transport", 1.0), ("Command or URL", 3.0), ("Agents", 1.8), ("Tools", 0.8), ("Auth", 0.9), ("Last seen", 1.1)];

/// A column's cell: its share of the row, less the Govern column.
fn cell(ix: usize) -> Div {
    let total: f32 = COLS.iter().map(|(_, w)| w).sum();
    div().w(relative(COLS[ix].1 / total)).flex_none().min_w_0().pr_3()
}

pub fn view(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let Some(o) = view.overview.as_ref() else { return v_flex().into_any_element() };
    let now = Utc::now();
    let muted = cx.theme().muted_foreground;
    let all: Vec<&McpServerSummary> = o.mcp_servers.iter().filter(|m| m.is_current()).collect();
    let p = palette(cx);
    let new = all.iter().filter(|m| m.is_new).count();
    let remote = all.iter().filter(|m| m.is_remote()).count();
    let agents: std::collections::HashSet<(String, String)> =
        all.iter().flat_map(|m| m.used_by().into_iter().map(|a| (m.source.id.clone(), a))).collect();

    let stats = h_flex()
        .id("mcp-stats")
        .gap_3()
        .child(stat("mcp-found", all.len(), "MCP servers found", None, cx))
        .child(stat("mcp-new", new, "new in the last 7 days", (new > 0).then_some(p.new), cx))
        .child(stat("mcp-remote", remote, "remote (HTTP or SSE)", None, cx))
        .child(stat("mcp-agents", agents.len(), "agents that reach them", None, cx));

    let query = view.mcp_search.read(cx).value().to_string();
    let shown: Vec<McpServerSummary> =
        o.mcp_servers.iter().filter(|m| matches(m, &query, view.mcp.transport)).cloned().collect();

    let toolbar = h_flex()
        .gap_2()
        .items_center()
        .child(div().w(px(320.)).child(Input::new(&view.mcp_search).cleanable(true)))
        .child(
            h_flex()
                .id("mcp-transport")
                .h(px(32.))
                .border_1()
                .border_color(cx.theme().border)
                .rounded(px(8.))
                .overflow_hidden()
                .bg(p.surface)
                .child(segment("mcp-all", "All", Transport::All, view, true, cx))
                .child(segment("mcp-local", "Local (stdio)", Transport::Local, view, false, cx))
                .child(segment("mcp-remote-only", "Remote", Transport::Remote, view, false, cx)),
        );

    let list = if shown.is_empty() {
        let text = if o.mcp_servers.is_empty() {
            "No MCP servers yet. Sources that list them, such as AWS Bedrock, report them here."
        } else {
            "No MCP servers match these filters."
        };
        div().id("mcp-empty").py_10().flex().justify_center().text_color(muted).child(text).into_any_element()
    } else {
        card(cx)
            .id("mcp-list")
            .overflow_hidden()
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(h_flex().flex_1().min_w_0().children(COLS.iter().enumerate().map(|(ix, (name, _))| cell(ix).child(name.to_string()))))
                    .child(div().w(px(96.)).flex_none()),
            )
            .children(shown.into_iter().enumerate().map(|(ix, m)| {
                let gone = m.status == AgentStatus::Gone;
                let key = m.key();
                let names = agent_names(&m, o);
                let name = m.name.clone();
                h_flex()
                    .id(("mcp-row", ix))
                    .group("mcp-row")
                    .px_4()
                    .py(px(10.))
                    .items_center()
                    .text_size(px(14.))
                    .when(ix > 0, |d| d.border_t_1().border_color(cx.theme().table_row_border))
                    .when(gone, |d| d.text_color(muted))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.surface_2))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_mcp(key.clone(), window, cx)))
                    .child(h_flex().flex_1().min_w_0().items_center().child(
                        cell(0).child(
                            h_flex()
                                .gap(px(6.))
                                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(m.name.clone()))
                                .when(m.is_new && !gone, |d| d.child(badge("New", Tone::New, cx)))
                                .when(gone, |d| d.child(badge("No longer reported", Tone::Plain, cx))),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(muted)
                                .child(m.source.name.clone().unwrap_or_else(|| m.source.id.clone())),
                        ),
                    )
                    .child(cell(1).child(transport_pill(&m, cx)))
                    .child(
                        cell(2).child(
                            div()
                                .truncate()
                                .font_family(theme::mono(cx))
                                .text_size(px(12.5))
                                .child(m.target().unwrap_or_else(|| "—".into())),
                        ),
                    )
                    .child(cell(3).child(div().truncate().child(if names.is_empty() {
                        "—".to_string()
                    } else {
                        names.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>().join(", ")
                    })))
                    .child(cell(4).child(m.tools().len().to_string()))
                    .child(cell(5).child(m.auth().unwrap_or_else(|| "—".into())))
                    .child(cell(6).child(fmt::ago(m.last_seen, now))))
                    .child(
                        h_flex().w(px(96.)).flex_none().justify_end().opacity(0.).group_hover("mcp-row", |s| s.opacity(1.)).child(
                            govern::button(("govern-mcp-row", ix), cx).on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_govern(Govern::mcp(name.clone(), "mcp-row"), cx);
                            })),
                        ),
                    )
            }))
            .into_any_element()
    };

    v_flex().id("mcp").w_full().gap_4().child(stats).child(toolbar).child(list).into_any_element()
}

fn section(title: String, note: Option<String>, body: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_baseline()
                .child(theme::heading(title, 20.))
                .children(note.map(|n| div().text_size(px(13.)).text_color(cx.theme().muted_foreground).child(n))),
        )
        .child(body)
}

fn kv(rows: Vec<(&'static str, Option<String>)>, cx: &App) -> Div {
    v_flex().gap_1().children(rows.into_iter().filter_map(|(k, v)| {
        let v = v?;
        Some(
            h_flex()
                .gap_3()
                .text_size(px(14.))
                .child(div().w(px(140.)).flex_none().text_color(cx.theme().muted_foreground).child(k))
                .child(div().flex_1().min_w_0().child(v)),
        )
    }))
}

/// One MCP server, in a dialog over the list.
pub fn dialog(view: &DeckardView, cx: &mut Context<DeckardView>) -> Option<Stateful<Div>> {
    let o = view.overview.as_ref()?;
    let m = view.mcp.selected.as_ref().and_then(|k| o.mcp_servers.iter().find(|m| &m.key() == k))?.clone();
    let now = Utc::now();
    let p = palette(cx);
    let names = agent_names(&m, o);
    let tools = m.tools();
    let raw = serde_json::to_string_pretty(&m.record).unwrap_or_default();

    let mut badges = h_flex().gap(px(6.)).flex_wrap().mt(px(6.)).child(transport_pill(&m, cx));
    if m.status == AgentStatus::Gone {
        badges = badges.child(badge("No longer reported", Tone::Plain, cx));
    }
    if m.is_new && m.is_current() {
        badges = badges.child(badge("New", Tone::New, cx));
    }

    let connected = section(
        format!("Connected agents {}", names.len()),
        Some("as its source reported them".into()),
        if names.is_empty() {
            div().text_size(px(14.)).text_color(cx.theme().muted_foreground).child("Its source didn't say which agents use it.").into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_wrap()
                .children(names.into_iter().enumerate().map(|(i, (name, key))| match key {
                    Some(key) => Button::new(("mcp-agent", i))
                        .outline()
                        .small()
                        .label(name)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_mcp(cx);
                            this.set_tab(Page::Agents, window, cx);
                            this.open_agent(key.clone(), window, cx);
                        }))
                        .into_any_element(),
                    None => badge(name, Tone::Plain, cx).into_any_element(),
                }))
                .into_any_element()
        },
        cx,
    );
    let source = [m.source.name.clone(), m.source.vendor.clone(), m.source.config_name.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let where_ = section(
        "Where it is".into(),
        None,
        kv(
            vec![
                ("Command or URL", m.target()),
                ("Transport", m.transport()),
                ("Auth", m.auth()),
                ("Runs on", m.runs_on()),
                ("How it was found", m.detection()),
                ("Source", Some(source)),
                ("External ID", Some(m.external_id.clone())),
            ],
            cx,
        ),
        cx,
    );
    let gives = section(
        "What it gives".into(),
        Some(fmt::plural(tools.len(), "tool", "tools")),
        if tools.is_empty() {
            div().text_size(px(14.)).text_color(cx.theme().muted_foreground).child("Its source didn't list its tools.").into_any_element()
        } else {
            h_flex()
                .gap_2()
                .flex_wrap()
                .children(tools.into_iter().map(|t| {
                    div()
                        .px_2()
                        .py(px(2.))
                        .rounded(px(6.))
                        .bg(p.surface_2)
                        .font_family(theme::mono(cx))
                        .text_size(px(12.5))
                        .child(t)
                }))
                .into_any_element()
        },
        cx,
    );
    let seen = section(
        "Seen".into(),
        None,
        v_flex()
            .gap_2()
            .child(kv(
                vec![
                    ("First seen", Some(format!("{} · {}", fmt::ago(m.first_seen, now), fmt::exact(m.first_seen)))),
                    ("Last seen", Some(format!("{} · {}", fmt::ago(m.last_seen, now), fmt::exact(m.last_seen)))),
                ],
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Reported in {}.", fmt::plural(m.sightings as usize, "scan", "scans"))),
            ),
        cx,
    );
    let warning = (m.is_remote() && m.auth().as_deref() == Some("none")).then(|| {
        div()
            .px_3()
            .py(px(10.))
            .rounded(px(8.))
            .bg(p.warn_soft)
            .text_color(p.warn)
            .text_size(px(13.))
            .child("It's reached over the network with no authentication: anything that can reach it can use its tools.")
    });
    let json_open = view.mcp.json_open;
    let copy = raw.clone();
    let json = v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    h_flex()
                        .id("mcp-toggle-json")
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Icon::new(if json_open { IconName::ChevronDown } else { IconName::ChevronRight }).size_3p5())
                        .child("Everything the source reported")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp.json_open = !this.mcp.json_open;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("mcp-copy-json")
                        .outline()
                        .small()
                        .label("Copy JSON")
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                ),
        )
        .when(json_open, |c| {
            c.child(div().p_3().rounded(px(8.)).bg(p.surface_2).font_family(theme::mono(cx)).text_size(px(12.)).child(raw))
        });

    let name = m.name.clone();
    let actions = h_flex()
        .gap_2()
        .child(govern::button("govern-mcp", cx).on_click(cx.listener(move |this, _, _, cx| {
            this.open_govern(Govern::mcp(name.clone(), "mcp-detail"), cx)
        })))
        .child(
            Button::new("mcp-close")
                .outline()
                .small()
                .icon(IconName::Close)
                .tooltip("Close (Esc)")
                .on_click(cx.listener(|this, _, _, cx| this.close_mcp(cx))),
        );
    let card = theme::dialog_card(680., cx)
        .id("mcp-dialog")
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
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(theme::glyph(theme::Glyph::Plug, cx.theme().muted_foreground, px(18.)))
                                .child(theme::heading(m.name.clone(), 28.)),
                        )
                        .child(badges),
                )
                .child(actions),
        )
        .child(
            v_flex()
                .id("mcp-detail")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(22.))
                .pt_4()
                .pb_6()
                .gap_5()
                .children(warning)
                .child(connected)
                .child(where_)
                .child(gives)
                .child(seen)
                .child(json),
        );
    let scrim = theme::scrim("mcp-scrim", cx).on_click(cx.listener(|this, _, _, cx| this.close_mcp(cx)));
    Some(theme::centred("mcp-layer", scrim, card))
}
