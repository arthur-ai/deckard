//! The first run: what Deckard does, what it needs, and its first scan of this machine.

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    spinner::Spinner,
    *,
};
use gpui_kit::*;

use super::{DeckardView, Screen};

fn panel(cx: &App) -> Div {
    v_flex().w(px(560.)).gap_4().text_color(cx.theme().foreground)
}

fn title(text: impl Into<SharedString>) -> Div {
    div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

fn para(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_base().line_height(rems(1.5)).text_color(cx.theme().muted_foreground).child(text.into())
}

fn hint(cx: &App) -> Div {
    div().text_sm().text_color(cx.theme().muted_foreground).child("Press Enter to continue.")
}

fn mark(cx: &App) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .child(
            div()
                .size(px(28.))
                .rounded_md()
                .bg(cx.theme().primary)
                .text_color(cx.theme().primary_foreground)
                .flex()
                .items_center()
                .justify_center()
                .font_weight(FontWeight::BOLD)
                .child("D"),
        )
        .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("Deckard"))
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
            .child(para(
                "What it finds stays on this computer. Deckard sends nothing anywhere.",
                cx,
            ))
            .child(
                h_flex().gap_3().items_center().child(
                    Button::new("welcome-continue")
                        .primary()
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
                        .label("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.start_first_scan(cx))),
                ),
            )
    } else {
        content.child(title("Starting the scan…"))
    };
    centered(content)
}

pub fn problem(heading: &str, detail: String, cx: &mut Context<DeckardView>) -> impl IntoElement {
    centered(panel(cx).child(mark(cx)).child(title(heading.to_string())).child(para(detail, cx)))
}
