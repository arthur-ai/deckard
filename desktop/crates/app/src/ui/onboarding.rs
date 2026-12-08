//! The first run: what Deckard does, what it needs, its first scan of this machine, and
//! then, if the user wants, the other sources to connect.

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    spinner::Spinner,
    *,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::sources::{CLASSES, id_of, is_local, kind_choices, kind_label, state_pill};
use super::{DeckardView, Screen, theme};

fn panel(cx: &App) -> Div {
    v_flex().w(px(560.)).gap_4().text_color(cx.theme().foreground)
}

fn title(text: impl Into<SharedString>) -> Div {
    super::theme::heading(text, 40.)
}

fn para(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_base().line_height(rems(1.5)).text_color(cx.theme().muted_foreground).child(text.into())
}

fn hint(cx: &App) -> Div {
    hint_text("Press Enter to continue.", cx)
}

fn hint_text(text: &str, cx: &App) -> Div {
    div().text_size(px(13.)).text_color(cx.theme().muted_foreground).child(text.to_string())
}

fn mark(_cx: &App) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .child(super::theme::owl(px(30.)))
        .child(super::theme::heading("Deckard", 26.))
}

fn centered(content: impl IntoElement) -> Div {
    v_flex().size_full().items_center().justify_center().child(content)
}

pub fn welcome(cx: &mut Context<DeckardView>) -> impl IntoElement {
    centered(
        panel(cx)
            .id("welcome")
            .child(mark(cx))
            .child(title("Find the AI agents on this computer"))
            .child(para(
                "Deckard looks for the AI agents installed here: coding agents, personal agents, \
                 AI browsers and extensions, and the tools they can reach. It only reads what is \
                 installed and changes nothing.",
                cx,
            ))
            .child(
                theme::privacy_note(
                    "Everything stays on this computer",
                    "Deckard never sends what it finds to Arthur or to any other third party.",
                    true,
                    cx,
                )
                .my_1(),
            )
            .child(
                h_flex().gap_3().items_center().child(
                    Button::new("welcome-continue")
                        .primary()
                        .large()
                        .label("Get started")
                        .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Permissions, window, cx))),
                ),
            )
            .child(hint(cx)),
    )
}

pub fn permissions(cx: &mut Context<DeckardView>) -> impl IntoElement {
    let body: Vec<Div> = if cfg!(target_os = "macos") {
        // TODO(macOS): detect whether the scan needs a grant (Full Disk Access or the
        // "data from other apps" prompt), show its state here, and open the right pane of
        // System Settings. Untested: see spikes/osquery/FINDINGS.md, macOS checklist.
        vec![
            para(
                "macOS may ask whether Deckard can read some folders where AI tools keep their \
                 files. Allow it, so the scan can see them. Anything Deckard can't read is listed \
                 as a blind spot, not left out silently.",
                cx,
            ),
            para("You can change this later in System Settings › Privacy & Security.", cx),
        ]
    } else {
        vec![
            para(
                "Deckard scans as you, so it sees what your account can read: your home folder, \
                 installed packages and apps, browser extensions and running processes.",
                cx,
            ),
            para("Linux needs no extra permission for that. Nothing runs as root.", cx),
        ]
    };
    centered(
        panel(cx)
            .id("permissions")
            .child(mark(cx))
            .child(title("Permissions"))
            .children(body)
            .child(
                h_flex().gap_3().child(
                    Button::new("permissions-continue")
                        .primary()
                        .large()
                        .label("Scan this computer")
                        .on_click(cx.listener(|this, _, window, cx| this.go(Screen::FirstScan, window, cx))),
                ),
            )
            .child(hint(cx)),
    )
}

pub fn first_scan(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let content = panel(cx).id("first-scan").child(mark(cx));
    let content = if let Some(started) = view.scanning {
        content
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(Spinner::new().large())
                    .child(title("Scanning this computer…")),
            )
            .child(
                div()
                    .id("scan-elapsed")
                    .text_lg()
                    .text_color(cx.theme().foreground)
                    .child(format!("{} s", (chrono::Utc::now() - started).num_seconds().max(0))),
            )
            .child(para(
                "Deckard is listing installed apps, browser extensions, packages, editor plugins and \
                 running processes, then matching them against its catalog of AI agents. This \
                 usually takes under a minute.",
                cx,
            ))
    } else if let Some(error) = &view.scan_error {
        content
            .child(title("The scan didn't finish"))
            .child(
                div()
                    .id("scan-error")
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().danger)
                    .text_sm()
                    .child(error.clone()),
            )
            .child(
                h_flex().gap_3().child(
                    Button::new("scan-retry")
                        .primary()
                        .large()
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.start_first_scan(cx))),
                ),
            )
    } else {
        content.child(title("Starting the scan…"))
    };
    centered(content)
}

/// After the first scan: how many agents it found, and whether to connect more sources now.
pub fn connect_ask(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let p = theme::palette(cx);
    let local = super::pipeline::source_id();
    let found = view
        .overview
        .as_ref()
        .map_or(0, |o| o.agents.iter().filter(|a| a.source.id == local && a.is_current()).count());
    centered(
        panel(cx)
            .id("connect-ask")
            .child(mark(cx))
            .child(
                h_flex()
                    .id("scan-done")
                    .gap_2()
                    .items_center()
                    .text_size(px(15.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ok)
                    .child(Icon::new(IconName::CircleCheck).text_color(p.ok))
                    .child(format!(
                        "Scan done: {} on this computer.",
                        crate::fmt::plural(found, "AI agent", "AI agents")
                    )),
            )
            .child(title("Do you want to connect more sources now?"))
            .child(para(
                "Agents also run in your clouds, on the computers your MDM manages, and behind your SIEM. \
                 Deckard can scan those too.",
                cx,
            ))
            .child(para("You can also do this later, from the Sources tab.", cx))
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        Button::new("connect-yes")
                            .primary()
                            .large()
                            .label("Yes, connect sources")
                            .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Connect, window, cx))),
                    )
                    .child(
                        Button::new("connect-no")
                            .outline()
                            .large()
                            .label("No, go to the dashboard")
                            .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Main, window, cx))),
                    ),
            )
            .child(hint_text("Press Enter to connect sources.", cx)),
    )
}

/// The kinds of source, grouped, each a button that opens the add dialog.
fn kinds(view: &DeckardView, cx: &mut Context<DeckardView>) -> Div {
    let types = view.sources.read(cx).types.clone();
    let choices = kind_choices(&types);
    v_flex().gap(px(14.)).mt_1().children(CLASSES.iter().filter_map(|(class, heading)| {
        let here: Vec<_> = choices.iter().filter(|t| t.class == *class).cloned().collect();
        if here.is_empty() {
            return None;
        }
        Some(
            v_flex()
                .gap_2()
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(heading.to_string()))
                .child(h_flex().gap_2().flex_wrap().children(here.into_iter().map(|t| {
                    let vendor = t.vendor.clone();
                    Button::new(SharedString::from(format!("connect-{}", t.vendor)))
                        .outline()
                        .label(kind_label(&t))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.sources.update(cx, |p, cx| p.start_add(&vendor, window, cx));
                        }))
                }))),
        )
    }))
}

/// Connect the other sources: the kinds to add, and those added so far with their state.
pub fn connect(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let added: Vec<_> = match &view.sources.read(cx).list {
        Ok(l) => l.iter().filter(|d| !is_local(d)).cloned().collect(),
        Err(_) => Vec::new(),
    };
    let any = !added.is_empty();
    let to_main = |this: &mut DeckardView, window: &mut Window, cx: &mut Context<DeckardView>| this.go(Screen::Main, window, cx);
    let border = cx.theme().border;
    let list = any.then(|| {
        v_flex().id("connected").border_t_1().border_color(border).children(added.iter().map(|d| {
            let id = id_of(d);
            let meta = [Some(d.vendor.clone()), d.fields.get("regions").or(d.fields.get("project_id")).cloned()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            h_flex()
                .justify_between()
                .items_center()
                .gap_3()
                .py(px(10.))
                .border_b_1()
                .border_color(border)
                .child(
                    v_flex()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(d.name.clone()))
                        .child(div().text_size(px(12.5)).text_color(cx.theme().muted_foreground).child(meta)),
                )
                .child(state_pill(&id, cx))
        }))
    });
    centered(
        v_flex()
            .id("connect-scroll")
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .py_10()
            .child(
                panel(cx)
                    .id("connect")
                    .child(mark(cx).when(!any, |m| {
                        m.child(div().flex_1()).child(
                            Button::new("connect-skip")
                                .outline()
                                .label("Go to the dashboard")
                                .on_click(cx.listener(move |this, _, window, cx| to_main(this, window, cx))),
                        )
                    }))
                    .child(title("Connect your other sources"))
                    .when(any, |c| {
                        c.child(para(
                            "Each source is scanning now, and its agents join this computer's on the dashboard. \
                             Add another, or go on.",
                            cx,
                        ))
                    })
                    .child(theme::privacy_note(
                        "What Deckard reads from your sources stays here too",
                        &format!(
                            "Deckard never sends your credentials, or anything it reads from the services you connect, \
                             to Arthur or to any other third party. Credentials stay in {}.",
                            cx.global::<super::AppState>().keychain
                        ),
                        false,
                        cx,
                    ))
                    .children(list)
                    .child(kinds(view, cx))
                    .when(any, |c| {
                        c.child(
                            h_flex().mt_2().child(
                                Button::new("connect-done")
                                    .primary()
                                    .large()
                                    .label("Go to the dashboard")
                                    .on_click(cx.listener(move |this, _, window, cx| to_main(this, window, cx))),
                            ),
                        )
                        .child(hint(cx))
                    }),
            ),
    )
}

pub fn problem(heading: &str, detail: String, cx: &mut Context<DeckardView>) -> impl IntoElement {
    centered(panel(cx).child(mark(cx)).child(title(heading.to_string())).child(para(detail, cx)))
}
