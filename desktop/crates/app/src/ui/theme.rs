//! Deckard's look: the Compose viewer's palette (`docker-compose/viewer/public/style.css`),
//! light and dark, following the system's appearance.
//!
//! gpui-kit's components read the theme below. What they have no slot for (the cards'
//! white surface, the soft badge backgrounds, the "new" blue) comes from [`Palette`].

use gpui_kit::component::theme::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const LIGHT: &str = "Deckard Light";
const DARK: &str = "Deckard Dark";

/// The two themes, in gpui-kit's theme file format. Colours are the viewer's CSS variables.
const THEMES: &str = r##"{
  "name": "Deckard",
  "themes": [
    {
      "name": "Deckard Light",
      "mode": "light",
      "font.size": 14,
      "radius": 8,
      "radius.lg": 12,
      "shadow": false,
      "colors": {
        "background": "#f7f7fa",
        "foreground": "#1b1928",
        "border": "#e3e1ec",
        "caret": "#1b1928",
        "ring": "#7c3aed",
        "selection.background": "#c4b5fd",
        "drag_border": "#7c3aed",
        "overlay": "#0a081459",
        "window.border": "#e3e1ec",
        "muted.background": "#f1f0f6",
        "muted.foreground": "#6b6880",
        "accent.background": "#efe7fd",
        "accent.foreground": "#7c3aed",
        "primary.background": "#7c3aed",
        "primary.hover.background": "#8b4cf0",
        "primary.active.background": "#6d28d9",
        "primary.foreground": "#ffffff",
        "secondary.background": "#ffffff",
        "secondary.hover.background": "#f1f0f6",
        "secondary.active.background": "#e9e7f1",
        "secondary.foreground": "#1b1928",
        "danger.background": "#c62f2f",
        "danger.foreground": "#ffffff",
        "success.background": "#138a4c",
        "success.foreground": "#ffffff",
        "warning.background": "#9a6200",
        "warning.foreground": "#ffffff",
        "info.background": "#1d64d8",
        "info.foreground": "#ffffff",
        "input.border": "#e3e1ec",
        "link": "#7c3aed",
        "link.hover": "#6d28d9",
        "link.active": "#6d28d9",
        "popover.background": "#ffffff",
        "popover.foreground": "#1b1928",
        "list.background": "#ffffff",
        "list.even.background": "#ffffff",
        "list.head.background": "#ffffff",
        "list.hover.background": "#f1f0f6",
        "list.active.background": "#efe7fd",
        "list.active.border": "#7c3aed",
        "list.highlight.foreground": "#7c3aed",
        "table.background": "#ffffff",
        "table.even.background": "#ffffff",
        "table.head.background": "#ffffff",
        "table.head.foreground": "#6b6880",
        "table.hover.background": "#f1f0f6",
        "table.active.background": "#efe7fd",
        "table.active.border": "#7c3aed",
        "table.row.border": "#e3e1ec",
        "tab.background": "#00000000",
        "tab.foreground": "#6b6880",
        "tab.active.background": "#00000000",
        "tab.active.foreground": "#1b1928",
        "tab_bar.background": "#00000000",
        "tab_bar.segmented.background": "#f1f0f6",
        "switch.background": "#d6d3e3",
        "progress_bar.background": "#7c3aed",
        "slider.bar.background": "#7c3aed",
        "slider.thumb.background": "#ffffff",
        "skeleton.background": "#f1f0f6",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#b9b5cce6",
        "scrollbar.thumb.hover.background": "#9c98b5",
        "group_box.background": "#ffffff",
        "group_box.foreground": "#1b1928",
        "title_bar.background": "#ffffff",
        "title_bar.border": "#e3e1ec",
        "status_bar.background": "#ffffff",
        "status_bar.border": "#e3e1ec",
        "accordion.background": "#ffffff",
        "description_list_label.foreground": "#6b6880"
      }
    },
    {
      "name": "Deckard Dark",
      "mode": "dark",
      "font.size": 14,
      "radius": 8,
      "radius.lg": 12,
      "shadow": false,
      "colors": {
        "background": "#131220",
        "foreground": "#ebe9f5",
        "border": "#312e48",
        "caret": "#ebe9f5",
        "ring": "#a78bfa",
        "selection.background": "#5b4a9a",
        "drag_border": "#a78bfa",
        "overlay": "#0000008c",
        "window.border": "#312e48",
        "muted.background": "#242238",
        "muted.foreground": "#9c98b5",
        "accent.background": "#2d2450",
        "accent.foreground": "#a78bfa",
        "primary.background": "#a78bfa",
        "primary.hover.background": "#b69dfb",
        "primary.active.background": "#8b6cf6",
        "primary.foreground": "#131220",
        "secondary.background": "#1c1a2c",
        "secondary.hover.background": "#242238",
        "secondary.active.background": "#2b2942",
        "secondary.foreground": "#ebe9f5",
        "danger.background": "#f27474",
        "danger.foreground": "#131220",
        "success.background": "#4ccf86",
        "success.foreground": "#131220",
        "warning.background": "#f0b84a",
        "warning.foreground": "#131220",
        "info.background": "#74a7ff",
        "info.foreground": "#131220",
        "input.border": "#312e48",
        "link": "#a78bfa",
        "link.hover": "#c4b5fd",
        "link.active": "#c4b5fd",
        "popover.background": "#1c1a2c",
        "popover.foreground": "#ebe9f5",
        "list.background": "#1c1a2c",
        "list.even.background": "#1c1a2c",
        "list.head.background": "#1c1a2c",
        "list.hover.background": "#242238",
        "list.active.background": "#2d2450",
        "list.active.border": "#a78bfa",
        "list.highlight.foreground": "#a78bfa",
        "table.background": "#1c1a2c",
        "table.even.background": "#1c1a2c",
        "table.head.background": "#1c1a2c",
        "table.head.foreground": "#9c98b5",
        "table.hover.background": "#242238",
        "table.active.background": "#2d2450",
        "table.active.border": "#a78bfa",
        "table.row.border": "#312e48",
        "tab.background": "#00000000",
        "tab.foreground": "#9c98b5",
        "tab.active.background": "#00000000",
        "tab.active.foreground": "#ebe9f5",
        "tab_bar.background": "#00000000",
        "tab_bar.segmented.background": "#242238",
        "switch.background": "#3a3754",
        "progress_bar.background": "#a78bfa",
        "slider.bar.background": "#a78bfa",
        "slider.thumb.background": "#ebe9f5",
        "skeleton.background": "#242238",
        "scrollbar.background": "#00000000",
        "scrollbar.thumb.background": "#4a4666e6",
        "scrollbar.thumb.hover.background": "#5d587d",
        "group_box.background": "#1c1a2c",
        "group_box.foreground": "#ebe9f5",
        "title_bar.background": "#1c1a2c",
        "title_bar.border": "#312e48",
        "status_bar.background": "#1c1a2c",
        "status_bar.border": "#312e48",
        "accordion.background": "#1c1a2c",
        "description_list_label.foreground": "#9c98b5"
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
    use_static_font(cx);
}

/// On Linux the system's UI font is often a variable one (Adwaita Sans, Cantarell), and
/// GPUI draws those at one weight only, so nothing would look bold. Use the first
/// installed family that ships separate bold files.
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

/// The viewer's colours that gpui-kit's theme has no slot for.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Cards, the header, the table and the drawer: white on the light grey page.
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub accent_soft: Hsla,
    pub bad_soft: Hsla,
    pub warn_soft: Hsla,
    pub new: Hsla,
    pub new_soft: Hsla,
    /// The viewer's `--warn` and `--bad`, as text on the soft backgrounds.
    pub warn: Hsla,
    pub bad: Hsla,
}

fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn palette(cx: &App) -> Palette {
    if cx.theme().mode == ThemeMode::Dark {
        Palette {
            surface: hex(0x1c1a2c),
            surface_2: hex(0x242238),
            accent_soft: hex(0x2d2450),
            bad_soft: hex(0x3b1d22),
            warn_soft: hex(0x3a2e15),
            new: hex(0x74a7ff),
            new_soft: hex(0x1b2b4a),
            warn: hex(0xf0b84a),
            bad: hex(0xf27474),
        }
    } else {
        Palette {
            surface: hex(0xffffff),
            surface_2: hex(0xf1f0f6),
            accent_soft: hex(0xefe7fd),
            bad_soft: hex(0xfde8e8),
            warn_soft: hex(0xfdf1d8),
            new: hex(0x1d64d8),
            new_soft: hex(0xe4eefd),
            warn: hex(0x9a6200),
            bad: hex(0xc62f2f),
        }
    }
}

/// The viewer's card: a white surface with a hairline border and a soft shadow.
pub fn card(cx: &App) -> Div {
    let p = palette(cx);
    let dark = cx.theme().mode == ThemeMode::Dark;
    div()
        .bg(p.surface)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(12.))
        .when(!dark, |d| {
            d.shadow(vec![
                BoxShadow {
                    color: hsla(250. / 360., 0.43, 0.11, 0.06),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                    inset: false,
                },
                BoxShadow {
                    color: hsla(250. / 360., 0.43, 0.11, 0.04),
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(8.),
                    spread_radius: px(0.),
                    inset: false,
                },
            ])
        })
}

/// A pill, the viewer's `.badge`, in one of its tones.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Bad,
    Warn,
    New,
    Accent,
}

pub fn badge(label: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let p = palette(cx);
    let (bg, fg) = match tone {
        Tone::Plain => (p.surface_2, cx.theme().muted_foreground),
        Tone::Bad => (p.bad_soft, p.bad),
        Tone::Warn => (p.warn_soft, p.warn),
        Tone::New => (p.new_soft, p.new),
        Tone::Accent => (p.accent_soft, cx.theme().primary),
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
