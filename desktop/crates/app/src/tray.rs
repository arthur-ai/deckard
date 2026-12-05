//! The tray icon, with Open, Scan now and Quit: how a Deckard running in the background is
//! reached.
//!
//!   Linux   a StatusNotifierItem over D-Bus (ksni, on its own thread), shown by any
//!           StatusNotifier host: KDE, waybar, quickshell, GNOME with the AppIndicator
//!           extension. GNOME without it shows nothing; launching Deckard again opens it.
//!   macOS   an NSStatusItem (tray-icon), created on the main thread. UNTESTED.
//!
//! Menu choices go down the same channel as every other request to the app.

use smol::channel::Sender;

use crate::Cmd;

/// Keep it for as long as the icon should show.
pub struct Tray {
    #[cfg(target_os = "linux")]
    _handle: Option<ksni::blocking::Handle<LinuxTray>>,
    #[cfg(target_os = "macos")]
    _icon: Option<tray_icon::TrayIcon>,
}

/// A 32×32 icon drawn in code, so no icon theme is needed: Deckard's purple disc.
fn pixels() -> (i32, Vec<u8>) {
    let n = 32i32;
    let mut argb = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x - n / 2, y - n / 2);
            let r2 = dx * dx + dy * dy;
            let outer = (n / 2 - 1) * (n / 2 - 1);
            let inner = (n / 2 - 7) * (n / 2 - 7);
            argb.extend_from_slice(match r2 {
                r if r <= inner => &[255, 255, 255, 255],
                r if r <= outer => &[255, 124, 58, 237],
                _ => &[0, 0, 0, 0],
            });
        }
    }
    (n, argb)
}

#[cfg(target_os = "linux")]
pub struct LinuxTray {
    tx: Sender<Cmd>,
}

#[cfg(target_os = "linux")]
impl LinuxTray {
    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send_blocking(cmd);
    }
}

#[cfg(target_os = "linux")]
impl ksni::Tray for LinuxTray {
    fn id(&self) -> String {
        crate::ui::APP_ID.into()
    }
    fn title(&self) -> String {
        "Deckard".into()
    }
    fn icon_name(&self) -> String {
        crate::ui::APP_ID.into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let (n, data) = pixels();
        vec![ksni::Icon { width: n, height: n, data }]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Deckard".into(),
            description: "Scanning for AI agents in the background".into(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Cmd::Open { activation_token: None });
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            StandardItem {
                label: "Open Deckard".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Open { activation_token: None })),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Scan now".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::ScanAll)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit Deckard".into(),
                activate: Box::new(|t: &mut Self| t.send(Cmd::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

impl Tray {
    /// Show the icon. A desktop with no tray host isn't an error: the icon just doesn't
    /// show, and launching Deckard again opens its window.
    #[cfg(target_os = "linux")]
    pub fn show(tx: Sender<Cmd>) -> Self {
        use ksni::blocking::TrayMethods as _;
        let handle = match (LinuxTray { tx }).spawn() {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("[deckard] no tray icon: {e}");
                None
            }
        };
        Self { _handle: handle }
    }

    /// UNTESTED: written against tray-icon 0.28's documented API; no Mac here. Must run on
    /// the main thread, inside the app's event loop.
    #[cfg(target_os = "macos")]
    pub fn show(tx: Sender<Cmd>) -> Self {
        use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
        use tray_icon::{Icon, TrayIconBuilder};

        let menu = Menu::new();
        let open = MenuItem::new("Open Deckard", true, None);
        let scan = MenuItem::new("Scan now", true, None);
        let quit = MenuItem::new("Quit Deckard", true, None);
        let separator = PredefinedMenuItem::separator();
        let _ = menu.append_items(&[&open as &dyn tray_icon::menu::IsMenuItem, &scan, &separator, &quit]);
        let (open_id, scan_id, quit_id) = (open.id().clone(), scan.id().clone(), quit.id().clone());
        let (n, argb) = pixels();
        // tray-icon wants RGBA; ksni's pixmap is ARGB.
        let rgba: Vec<u8> = argb.chunks(4).flat_map(|p| [p[1], p[2], p[3], p[0]]).collect();
        let icon = Icon::from_rgba(rgba, n as u32, n as u32).ok();
        let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Deckard");
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        let built = builder.build();
        std::thread::spawn(move || {
            while let Ok(event) = MenuEvent::receiver().recv() {
                let cmd = if event.id == open_id {
                    Cmd::Open { activation_token: None }
                } else if event.id == scan_id {
                    Cmd::ScanAll
                } else if event.id == quit_id {
                    Cmd::Quit
                } else {
                    continue;
                };
                if tx.send_blocking(cmd).is_err() {
                    break;
                }
            }
        });
        Self { _icon: built.map_err(|e| eprintln!("[deckard] no menu bar icon: {e}")).ok() }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn show(_tx: Sender<Cmd>) -> Self {
        Self {}
    }
}
