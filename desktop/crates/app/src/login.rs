//! Start Deckard in the background when the user logs in.
//!
//!   Linux   an XDG autostart entry, `$XDG_CONFIG_HOME/autostart/ai.arthur.deckard.desktop`
//!           (honoured by GNOME, KDE and others, and on Hyprland by uwsm or dex)
//!   macOS   a LaunchAgent, `~/Library/LaunchAgents/ai.arthur.deckard.plist`. UNTESTED.
//!           A signed app should register with SMAppService instead, so it appears under
//!           Login Items rather than as a background item; that needs the signed bundle.
//!
//! The entry runs the binary the user launched (the AppImage itself, when run from one)
//! with `--background`.

use std::path::{Path, PathBuf};

pub const FILE_STEM: &str = "ai.arthur.deckard";

/// Where the entry goes, under `home` and `config_home` (`$XDG_CONFIG_HOME`, if set).
pub fn entry_path(home: &Path, config_home: Option<&Path>) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents").join(format!("{FILE_STEM}.plist"))
    } else {
        config_home
            .filter(|c| c.is_absolute())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| home.join(".config"))
            .join("autostart")
            .join(format!("{FILE_STEM}.desktop"))
    }
}

/// The program to start: the AppImage when running from one (its mount point changes on
/// every run), else this executable.
pub fn program() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE").filter(|a| !a.is_empty()) {
        Some(a) => Ok(PathBuf::from(a)),
        None => std::env::current_exe(),
    }
}

pub fn contents(program: &Path) -> String {
    let p = program.display().to_string();
    if cfg!(target_os = "macos") {
        let x = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>Label</key><string>{FILE_STEM}</string>\n\
             <key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>\n\
             <key>RunAtLoad</key><true/>\n\
             </dict></plist>\n",
            x(&p)
        )
    } else {
        // Desktop Entry Exec quoting: a quoted argument escapes ", `, $ and \.
        let quoted: String = p
            .chars()
            .flat_map(|c| match c {
                '"' | '`' | '$' | '\\' => vec!['\\', c],
                c => vec![c],
            })
            .collect();
        format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Deckard\n\
             Comment=Find the AI agents on this computer\n\
             Exec=\"{quoted}\" --background\n\
             Icon={FILE_STEM}\n\
             Terminal=false\n\
             NoDisplay=true\n\
             X-GNOME-Autostart-enabled=true\n"
        )
    }
}

/// Add or remove the entry. Idempotent; only rewrites a file whose contents differ.
pub fn apply(enabled: bool, entry: &Path, program: &Path) -> std::io::Result<()> {
    if !enabled {
        return match std::fs::remove_file(entry) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let want = contents(program);
    if std::fs::read_to_string(entry).ok().as_deref() == Some(want.as_str()) {
        return Ok(());
    }
    if let Some(dir) = entry.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = entry.with_extension("tmp");
    std::fs::write(&tmp, want)?;
    std::fs::rename(tmp, entry)
}

/// Apply the user's setting for this user's real login.
pub fn apply_for_user(enabled: bool) -> std::io::Result<()> {
    if std::env::var_os("DECKARD_NO_AUTOSTART").is_some() {
        return Ok(());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| std::io::Error::other("HOME is not set"))?;
    let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    apply(enabled, &entry_path(&home, config_home.as_deref()), &program()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn the_autostart_entry_is_written_quoted_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let entry = entry_path(dir.path(), None);
        assert!(entry.ends_with(".config/autostart/ai.arthur.deckard.desktop"));
        let program = Path::new("/opt/My Apps/Deckard \"beta\".AppImage");
        apply(true, &entry, program).unwrap();
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.contains("Exec=\"/opt/My Apps/Deckard \\\"beta\\\".AppImage\" --background"), "{text}");
        apply(true, &entry, program).unwrap();
        apply(false, &entry, program).unwrap();
        assert!(!entry.exists());
        apply(false, &entry, program).unwrap();
        let xdg = dir.path().join("xdg");
        assert_eq!(entry_path(dir.path(), Some(&xdg)), xdg.join("autostart/ai.arthur.deckard.desktop"));
    }
}
