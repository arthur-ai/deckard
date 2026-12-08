//! "Govern with Arthur": what Arthur would let the user do about an agent or MCP server
//! Deckard found, and a link to talk to the Arthur team. Deckard sends nothing about it:
//! the link opens in the browser with only where in the app it was clicked.

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    *,
};
use gpui_kit::*;

use super::theme::{self, Glyph};
use super::DeckardView;

/// What is being governed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Agent,
    McpServer,
}

/// An open Govern dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Govern {
    pub name: String,
    pub what: What,
    /// Where in the app it was opened, for the link's `utm_content`.
    pub at: &'static str,
}

impl Govern {
    pub fn agent(name: impl Into<String>, at: &'static str) -> Self {
        Self { name: name.into(), what: What::Agent, at }
    }

    pub fn mcp(name: impl Into<String>, at: &'static str) -> Self {
        Self { name: name.into(), what: What::McpServer, at }
    }

    pub fn url(&self) -> String {
        format!(
            "https://www.arthur.ai/book-demo?utm_source=deckard&utm_medium=product&utm_campaign=deckard-govern&utm_content={}",
            self.at
        )
    }
}

/// The small Govern button on a row or a dialog's head.
pub fn button(id: impl Into<ElementId>, cx: &App) -> Button {
    Button::new(id)
        .outline()
        .small()
        .child(
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(theme::glyph(Glyph::Shield, cx.theme().foreground, px(13.)))
                .child("Govern"),
        )
}

fn point(text: String, cx: &App) -> Div {
    h_flex()
        .gap(px(10.))
        .items_start()
        .child(div().mt(px(2.)).child(Icon::new(IconName::Check).size_3p5().text_color(theme::palette(cx).new)))
        .child(div().flex_1().child(text))
}

pub fn dialog(g: &Govern, cx: &mut Context<DeckardView>) -> AnyElement {
    let (what, body, first) = match g.what {
        What::Agent => (
            "agent",
            format!("Deckard shows you where {} runs. Arthur lets you act on it.", g.name),
            "Remove or block agents you don't want",
        ),
        What::McpServer => (
            "MCP server",
            format!("Deckard shows you which agents reach {}. Arthur lets you act on it.", g.name),
            "Block MCP servers you don't want agents to reach",
        ),
    };
    let muted = cx.theme().muted_foreground;
    let url = g.url();
    let card = theme::dialog_card(480., cx)
        .id("govern-dialog")
        .text_size(px(14.))
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .px(px(22.))
                .pt(px(22.))
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(theme::glyph(Glyph::Shield, muted, px(13.)))
                                .child("Govern with Arthur"),
                        )
                        .child(theme::heading(format!("Govern {}", g.name), 30.).id("govern-title")),
                )
                .child(
                    Button::new("govern-close")
                        .outline()
                        .small()
                        .icon(IconName::Close)
                        .on_click(cx.listener(|this, _, _, cx| this.close_govern(cx))),
                ),
        )
        .child(
            v_flex()
                .px(px(22.))
                .pt_3()
                .gap(px(14.))
                .child(div().text_size(px(15.)).line_height(rems(1.5)).text_color(theme::palette(cx).ink_soft).child(body))
                .child(
                    v_flex()
                        .gap_2()
                        .child(point(first.into(), cx))
                        .child(point("Enforce policies the agents you keep must follow".into(), cx))
                        .child(point("Respond automatically when a policy is broken".into(), cx)),
                ),
        )
        .child(
            h_flex()
                .justify_end()
                .items_center()
                .gap_2()
                .px(px(22.))
                .pt_5()
                .child(Button::new("govern-not-now").ghost().label("Not now").on_click(cx.listener(|this, _, _, cx| this.close_govern(cx))))
                .child(
                    Button::new("govern-talk")
                        .primary()
                        .child(h_flex().gap_2().items_center().child("Talk to the Arthur Team").child(Icon::new(IconName::ExternalLink).size_3()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.open_url(&url);
                            this.close_govern(cx);
                        })),
                ),
        )
        .child(
            div()
                .px(px(22.))
                .pt_3()
                .pb(px(18.))
                .text_right()
                .text_xs()
                .text_color(muted)
                .child(format!("Opens arthur.ai in your browser. Deckard sends nothing about this {what}.")),
        );
    let scrim = theme::scrim("govern-scrim", cx).on_click(cx.listener(|this, _, _, cx| this.close_govern(cx)));
    theme::centred("govern-layer", scrim, card).into_any_element()
}
