//! Deckard's look: the Arthur brand (the 2026 arthur.ai redesign), light and dark,
//! following the system's appearance.
//!
//! Warm cream pages, near-black ink with a red-brown cast, white cards, sky-blue accents
//! and a rust-brown band for the call to action. Body text is Inter; headings and big
//! figures are Instrument Serif, a condensed display serif. Both are bundled (OFL, in
//! `assets/fonts`) so the app looks the same on every machine.
//!
//! gpui-kit's components read the theme below. What they have no slot for (the cards'
//! surface, the soft badge backgrounds, the "new" blue, the brand band) comes from
//! [`Palette`].

use gpui_kit::component::theme::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const LIGHT: &str = "Deckard Light";
const DARK: &str = "Deckard Dark";

/// The two themes, in gpui-kit's theme file format. Light colours are sampled from the
/// arthur.ai redesign; dark is the same palette inverted onto a brown-black.
const THEMES: &str = r##"{
  "name": "Deckard",
  "themes": [
    {
      "name": "Deckard Light",
      "mode": "light",
      "font.family": "Inter",
      "font.size": 14,
      "radius": 8,
      "radius.lg": 16,
      "shadow": false,
      "colors": {
        "background": "#f8f7f4",
        "foreground": "#260b0c",
        "border": "#e8e2dc",
        "caret": "#260b0c",
        "ring": "#2c95e3",
        "selection.background": "#cfe6f8",
        "drag_border": "#2c95e3",
        "overlay": "#260b0c59",
        "window.border": "#e8e2dc",
        "muted.background": "#f3f0e9",
        "muted.foreground": "#7a6a68",
        "accent.background": "#f3f0e9",
        "accent.foreground": "#260b0c",
        "primary.background": "#260b0c",
        "primary.hover.background": "#3d1e1d",
        "primary.active.background": "#150506",
        "primary.foreground": "#ffffff",
        "secondary.background": "#fffdfc",
        "secondary.hover.background": "#f3f0e9",
        "secondary.active.background": "#eae3d6",
        "secondary.foreground": "#260b0c",
        "danger.background": "#b3261e",
        "danger.foreground": "#ffffff",
        "success.background": "#2e7d4f",
        "success.foreground": "#ffffff",
        "warning.background": "#8a5a00",
        "warning.foreground": "#ffffff",
        "info.background": "#1a72b8",
        "info.foreground": "#ffffff",
        "input.border": "#dcd4cd",
        "link": "#1a72b8",
        "link.hover": "#145d96",
        "link.active": "#145d96",
        "popover.background": "#fffdfc",
        "popover.foreground": "#260b0c",
        "list.background": "#fffdfc",
        "list.even.background": "#fffdfc",
        "list.head.background": "#fffdfc",
        "list.hover.background": "#f8f5ef",
        "list.active.background": "#f3f0e9",
        "list.active.border": "#260b0c",
        "list.highlight.foreground": "#1a72b8",
        "table.background": "#fffdfc",
        "table.even.background": "#fffdfc",
        "table.head.background": "#fffdfc",
        "table.head.foreground": "#7a6a68",
        "table.hover.background": "#f8f5ef",
        "table.active.background": "#f3f0e9",
        "table.active.border": "#260b0c",
        "table.row.border": "#eee9e3",
        "tab.background": "#00000000",
        "tab.foreground": "#7a6a68",
        "tab.active.background": "#00000000",
        "tab.active.foreground": "#260b0c",
        "tab_bar.background": "#00000000",
        "tab_bar.segmented.background": "#f3f0e9",
        "switch.background": "#dcd4cd",
        "progress_bar.background": "#2c95e3",
        "slider.bar.background": "#2c95e3",
        "slider.thumb.background": "#ffffff",
        "skeleton.background": "#f3f0e9",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#c3bcbae6",
        "scrollbar.thumb.hover.background": "#8f8180",
        "group_box.background": "#fffdfc",
        "group_box.foreground": "#260b0c",
        "title_bar.background": "#fffdfc",
        "title_bar.border": "#e8e2dc",
        "status_bar.background": "#fffdfc",
        "status_bar.border": "#e8e2dc",
        "accordion.background": "#fffdfc",
        "description_list_label.foreground": "#7a6a68"
      }
    },
    {
      "name": "Deckard Dark",
      "mode": "dark",
      "font.family": "Inter",
      "font.size": 14,
      "radius": 8,
      "radius.lg": 16,
      "shadow": false,
      "colors": {
        "background": "#170a0a",
        "foreground": "#f8f7f4",
        "border": "#3b2826",
        "caret": "#f8f7f4",
        "ring": "#5ab0ee",
        "selection.background": "#1f4f78",
        "drag_border": "#5ab0ee",
        "overlay": "#0000008c",
        "window.border": "#3b2826",
        "muted.background": "#2d1d1c",
        "muted.foreground": "#b5a7a4",
        "accent.background": "#3a2724",
        "accent.foreground": "#f8f7f4",
        "primary.background": "#f8f7f4",
        "primary.hover.background": "#ffffff",
        "primary.active.background": "#e6e0d8",
        "primary.foreground": "#260b0c",
        "secondary.background": "#221414",
        "secondary.hover.background": "#2d1d1c",
        "secondary.active.background": "#3a2724",
        "secondary.foreground": "#f8f7f4",
        "danger.background": "#f08a7e",
        "danger.foreground": "#170a0a",
        "success.background": "#6ccb93",
        "success.foreground": "#170a0a",
        "warning.background": "#e9b85a",
        "warning.foreground": "#170a0a",
        "info.background": "#5ab0ee",
        "info.foreground": "#170a0a",
        "input.border": "#4a3431",
        "link": "#5ab0ee",
        "link.hover": "#8ccbf5",
        "link.active": "#8ccbf5",
        "popover.background": "#221414",
        "popover.foreground": "#f8f7f4",
        "list.background": "#221414",
        "list.even.background": "#221414",
        "list.head.background": "#221414",
        "list.hover.background": "#2d1d1c",
        "list.active.background": "#3a2724",
        "list.active.border": "#f8f7f4",
        "list.highlight.foreground": "#5ab0ee",
        "table.background": "#221414",
        "table.even.background": "#221414",
        "table.head.background": "#221414",
        "table.head.foreground": "#b5a7a4",
        "table.hover.background": "#2d1d1c",
        "table.active.background": "#3a2724",
        "table.active.border": "#f8f7f4",
        "table.row.border": "#3b2826",
        "tab.background": "#00000000",
        "tab.foreground": "#b5a7a4",
        "tab.active.background": "#00000000",
        "tab.active.foreground": "#f8f7f4",
        "tab_bar.background": "#00000000",
        "tab_bar.segmented.background": "#2d1d1c",
        "switch.background": "#4a3431",
        "progress_bar.background": "#5ab0ee",
        "slider.bar.background": "#5ab0ee",
        "slider.thumb.background": "#f8f7f4",
        "skeleton.background": "#2d1d1c",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#5a4441e6",
        "scrollbar.thumb.hover.background": "#7a6360",
        "group_box.background": "#221414",
        "group_box.foreground": "#f8f7f4",
        "title_bar.background": "#221414",
        "title_bar.border": "#3b2826",
        "status_bar.background": "#221414",
        "status_bar.border": "#3b2826",
        "accordion.background": "#221414",
        "description_list_label.foreground": "#b5a7a4"
      }
    }
  ]
}"##;

/// Register Deckard's themes and use the one the system's appearance asks for.
pub fn install(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    if let Err(e) = registry.load_themes_from_str(THEMES) {
        eprintln!("[deckard] the theme didn't load, so the default look is used: {e}");
        return;
    }
    let (Some(light), Some(dark)) = (registry.themes().get(LIGHT).cloned(), registry.themes().get(DARK).cloned()) else {
        return;
    };
    {
        let theme = Theme::global_mut(cx);
        theme.light_theme = light;
        theme.dark_theme = dark;
    }
    Theme::change(cx.window_appearance(), None, cx);
    if let Err(e) = load_fonts(cx) {
        eprintln!("[deckard] the bundled fonts didn't load, so a system font is used: {e}");
        use_static_font(cx);
    }
}

/// The heading face: headings, the wordmark and the big figures.
pub const DISPLAY: &str = "Instrument Serif";

/// Register the bundled fonts. Static files, one per weight: GPUI draws a variable font
/// at one weight only, so nothing would look bold.
fn load_fonts(cx: &mut App) -> anyhow::Result<()> {
    use std::borrow::Cow;
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-SemiBold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/Inter-Bold.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../../assets/fonts/InstrumentSerif-Regular.ttf").as_slice()),
    ])
}

/// Without the bundled fonts on Linux the system's UI font is often a variable one
/// (Adwaita Sans, Cantarell), drawn at one weight only. Use the first installed family
/// that ships separate bold files.
fn use_static_font(cx: &mut App) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let installed = cx.text_system().all_font_names();
    let pick = ["Noto Sans", "Liberation Sans", "DejaVu Sans"].into_iter().find(|f| installed.iter().any(|i| i == f));
    if let Some(family) = pick {
        Theme::update(cx, |t| t.font_family = family.into());
    }
}

/// The monospace family: paths, IDs and the raw JSON.
pub fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

/// Follow the system's appearance in this window from now on.
pub fn follow_appearance(window: &mut Window, cx: &mut App) -> Subscription {
    Theme::sync_system_appearance(Some(window), cx);
    window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))
}

/// Text in the heading face, which has one weight: the size sets its emphasis.
pub fn heading(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family(DISPLAY)
        .font_weight(FontWeight::NORMAL)
        .text_size(px(size))
        .line_height(px((size * 1.1).round()))
        .child(text.into())
}

/// The brand's colours that gpui-kit's theme has no slot for.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Cards, the header, the table and the drawer: warm white on the cream page.
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub accent_soft: Hsla,
    pub bad_soft: Hsla,
    pub warn_soft: Hsla,
    pub new: Hsla,
    pub new_soft: Hsla,
    /// Warning and failure text on the soft backgrounds.
    pub warn: Hsla,
    pub bad: Hsla,
    /// The rust-brown band behind the call to action, and the text on it.
    pub brand: Hsla,
    pub on_brand: Hsla,
    /// The sky blue of the brand's call-to-action button.
    pub sky: Hsla,
    /// "Scanning fine" and "Connected".
    pub ok: Hsla,
    pub ok_soft: Hsla,
    /// Secondary text on a card, a step darker than muted.
    pub ink_soft: Hsla,
}

fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn palette(cx: &App) -> Palette {
    if cx.theme().mode == ThemeMode::Dark {
        Palette {
            surface: hex(0x221414),
            surface_2: hex(0x2d1d1c),
            accent_soft: hex(0x3a2724),
            bad_soft: hex(0x3d1a17),
            warn_soft: hex(0x3a2c12),
            new: hex(0x5ab0ee),
            new_soft: hex(0x14304a),
            warn: hex(0xe9b85a),
            bad: hex(0xf08a7e),
            brand: hex(0x601f11),
            on_brand: hex(0xf8f7f4),
            sky: hex(0x2c95e3),
            ok: hex(0x6ccb93),
            ok_soft: hex(0x16301f),
            ink_soft: hex(0xcbbeba),
        }
    } else {
        Palette {
            surface: hex(0xfffdfc),
            surface_2: hex(0xf3f0e9),
            accent_soft: hex(0xeae3d6),
            bad_soft: hex(0xfbe7e3),
            warn_soft: hex(0xf8edd3),
            new: hex(0x1a72b8),
            new_soft: hex(0xe3f0fb),
            warn: hex(0x8a5a00),
            bad: hex(0xb3261e),
            brand: hex(0x601f11),
            on_brand: hex(0xf8f7f4),
            sky: hex(0x2c95e3),
            ok: hex(0x0f7340),
            ok_soft: hex(0xe3f5ea),
            ink_soft: hex(0x5c4a48),
        }
    }
}

/// The brand's card: a flat warm-white surface with a hairline edge, no shadow.
pub fn card(cx: &App) -> Div {
    div().bg(palette(cx).surface).border_1().border_color(cx.theme().border).rounded(px(16.))
}

/// A pill, in one of its tones.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Bad,
    Warn,
    New,
    Accent,
    Ok,
}

pub fn badge(label: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let p = palette(cx);
    let (bg, fg) = match tone {
        Tone::Plain => (p.surface_2, cx.theme().muted_foreground),
        Tone::Bad => (p.bad_soft, p.bad),
        Tone::Warn => (p.warn_soft, p.warn),
        Tone::New => (p.new_soft, p.new),
        Tone::Accent => (p.accent_soft, cx.theme().primary),
        Tone::Ok => (p.ok_soft, p.ok),
    };
    div()
        .flex_none()
        .px(px(8.))
        .py(px(1.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(label.into())
}

/// The owl, the app icon and the viewer's logo.
pub fn owl(size: Pixels) -> Img {
    static OWL: std::sync::OnceLock<std::sync::Arc<Image>> = std::sync::OnceLock::new();
    let image = OWL
        .get_or_init(|| {
            std::sync::Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                include_bytes!("../../../../packaging/linux/ai.arthur.deckard.svg").to_vec(),
            ))
        })
        .clone();
    img(image).w(size).h(size * (95. / 91.))
}

// ---------------------------------------------------------------- shared pieces

/// Icons the bundled set lacks, drawn from the design's own paths.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Glyph {
    /// Privacy: what stays on this computer.
    Lock,
    /// Govern with Arthur.
    Shield,
    /// An MCP server.
    Plug,
}

impl Glyph {
    fn body(self) -> &'static str {
        match self {
            Glyph::Lock => r#"<rect x="4" y="9" width="12" height="8.5" rx="2"/><path d="M6.8 9V6.5a3.2 3.2 0 0 1 6.4 0V9"/><path d="M10 12.4v1.8"/>"#,
            Glyph::Shield => r#"<path d="M10 2l6.2 2.5v5c0 4-2.8 7.1-6.2 8.7-3.4-1.6-6.2-4.7-6.2-8.7v-5L10 2z"/>"#,
            Glyph::Plug => r#"<path d="M7.5 2v4.4M12.5 2v4.4M5.6 6.3h8.8v3.1a4.4 4.4 0 0 1-8.8 0V6.3zM10 13.8v4.4"/>"#,
        }
    }
}

/// `glyph` in `color`, `size` square. Each colour is drawn once and kept.
pub fn glyph(g: Glyph, color: Hsla, size: Pixels) -> Img {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(Glyph, u32), Arc<Image>>>> = OnceLock::new();
    let rgba = color.to_rgb();
    let hex = (((rgba.r * 255.) as u32) << 16) | (((rgba.g * 255.) as u32) << 8) | ((rgba.b * 255.) as u32);
    let image = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry((g, hex))
        .or_insert_with(|| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 20 20" fill="none" stroke="#{hex:06x}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
                g.body()
            );
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone();
    img(image).flex_none().w(size).h(size)
}

/// The dark layer under a dialog. Give it a click handler that closes the dialog.
pub fn scrim(id: &'static str, cx: &App) -> Stateful<Div> {
    div().id(id).absolute().inset_0().occlude().bg(cx.theme().overlay)
}

/// A dialog's card, centred over everything by [`centred`].
pub fn dialog_card(width: f32, cx: &App) -> Div {
    v_flex()
        .w(px(width))
        .max_w(relative(0.94))
        .max_h(relative(0.92))
        .bg(palette(cx).surface)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(16.))
        .shadow_lg()
        .occlude()
        .overflow_hidden()
}

/// Centre `content` over the window, above `scrim`.
pub fn centred(id: &'static str, scrim: impl IntoElement, content: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .child(scrim)
        .child(div().absolute().inset_0().flex().items_center().justify_center().child(content))
}

/// A dialog's head: an optional small label over the title, a line under it, and the
/// actions on the right (Govern, Close).
pub fn dialog_head(eyebrow: Option<&str>, title: impl Into<SharedString>, sub: Option<Div>, actions: impl IntoElement, cx: &App) -> Div {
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
                .flex_1()
                .children(eyebrow.map(|e| {
                    div().mb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(e.to_string())
                }))
                .child(heading(title, 28.))
                .children(sub),
        )
        .child(h_flex().flex_none().gap_2().child(actions))
}

/// The note that says what stays on this computer, with its lock.
pub fn privacy_note(title: &str, body: &str, large: bool, cx: &App) -> Div {
    let p = palette(cx);
    let ring = if large { px(40.) } else { px(36.) };
    h_flex()
        .items_start()
        .gap(px(14.))
        .px(px(if large { 18. } else { 16. }))
        .py(px(if large { 16. } else { 14. }))
        .bg(p.surface)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(16.))
        .child(
            div()
                .flex_none()
                .size(ring)
                .rounded_full()
                .bg(p.new_soft)
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(Glyph::Lock, p.new, px(20.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_size(px(if large { 16. } else { 15. })).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
                .child(div().text_size(px(if large { 15. } else { 14. })).line_height(rems(1.5)).text_color(p.ink_soft).child(body.to_string())),
        )
}

/// A source's state as a pill: scanning, fine with how many agents, or failed.
pub fn status_pill(text: impl Into<SharedString>, tone: Tone, spinning: bool, cx: &App) -> Div {
    let p = palette(cx);
    let (bg, fg) = match tone {
        Tone::Plain => (p.surface_2, cx.theme().muted_foreground),
        Tone::Bad => (p.bad_soft, p.bad),
        Tone::Warn => (p.warn_soft, p.warn),
        Tone::New => (p.new_soft, p.new),
        Tone::Accent => (p.accent_soft, cx.theme().primary),
        Tone::Ok => (p.ok_soft, p.ok),
    };
    h_flex()
        .flex_none()
        .gap(px(6.))
        .items_center()
        .px(px(10.))
        .py(px(2.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(spinning, |d| d.child(gpui_kit::component::spinner::Spinner::new().xsmall().color(fg)))
        .child(text.into())
}
