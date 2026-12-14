//! Settings: running in the background, notifications, where scans go besides this
//! computer (the Destination, in `destination.rs`), and where credentials are kept.

use gpui_kit::component::{switch::Switch, *};
use gpui_kit::*;

use super::{AppState, DeckardView};
use crate::config_file::DEFAULT_INTERVAL;

fn group(title: &str, cx: &App) -> Div {
    v_flex().gap_3().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.to_uppercase()),
    )
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().pl(px(44.)).text_sm().text_color(cx.theme().muted_foreground).child(text.into())
}

pub fn view(view: &DeckardView, cx: &mut Context<DeckardView>) -> impl IntoElement {
    let s = view.settings.clone();
    let state = cx.global::<AppState>();
    let keychain = state.keychain.clone();
    let warning = state.keychain_warning.clone();
    let data = view.paths.root().display().to_string();

    let background = group("Background", cx)
        .child(
            Switch::new("keep-in-background")
                .checked(s.keep_in_background)
                .label("Keep scanning in the background")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.keep_in_background = on, window, cx)
                })),
        )
        .child(note(
            if cfg!(target_os = "macos") {
                "Closing the window keeps Deckard running in the menu bar, so its scheduled scans and notifications go on."
            } else {
                "Closing the window keeps Deckard running, with its icon in the tray, so its scheduled scans and \
                 notifications go on. Turn it off and closing the window quits Deckard."
            },
            cx,
        ))
        .child(
            Switch::new("launch-at-login")
                .checked(s.launch_at_login && s.keep_in_background)
                .disabled(!s.keep_in_background)
                .label("Start Deckard when I log in")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.launch_at_login = on, window, cx)
                })),
        )
        .child(note(format!("Each source is scanned every {DEFAULT_INTERVAL} while Deckard runs."), cx));

    let notifications = group("Notifications", cx)
        .child(
            Switch::new("notify-new")
                .checked(s.notify_new_agents)
                .label("When a scan finds a new AI agent")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.notify_new_agents = on, window, cx)
                })),
        )
        .child(
            Switch::new("notify-new-mcp")
                .checked(s.notify_new_mcp_servers)
                .label("When a scan finds a new MCP server")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.notify_new_mcp_servers = on, window, cx)
                })),
        )
        .child(note(
            "The notification says when the server takes requests with no authentication. \
             A source's first scan only sets what it already has, and never notifies.",
            cx,
        ))
        .child(
            Switch::new("notify-failing")
                .checked(s.notify_failing_scans)
                .label("When a scan fails")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.notify_failing_scans = on, window, cx)
                })),
        )
        .child(
            Switch::new("notify-blind")
                .checked(s.notify_blind_spots)
                .label("When a scan couldn't look everywhere")
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let on = *on;
                    this.change_settings(|s| s.notify_blind_spots = on, window, cx)
                })),
        )
        .child(note("Refused permissions, machines it couldn't read, or parts of this computer it couldn't see.", cx));

    let storage = group("Credentials and data", cx)
        .child(div().id("keychain").text_sm().child(format!("Source credentials are kept in {keychain}.")))
        .children(warning.map(|w| {
            div()
                .id("keychain-warning")
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .text_sm()
                .child(w)
        }))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Deckard keeps what it finds, and its list of sources, in {data}.")),
        );

    v_flex()
        .id("settings")
        .size_full()
        .overflow_y_scroll()
        .pt_5()
        .pb_6()
        .gap_8()
        .max_w(px(720.))
        .child(background)
        .child(notifications)
        .child(group("Destination", cx).child(view.destination.clone()))
        .child(storage)
}
