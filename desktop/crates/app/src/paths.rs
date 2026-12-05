//! Where Deckard keeps its data: the inventory, this machine's latest scan, and settings.
//!
//!   Linux   $XDG_DATA_HOME/deckard, else ~/.local/share/deckard
//!   macOS   ~/Library/Application Support/Deckard
//!
//! `DECKARD_DATA_DIR` overrides both.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_location() -> anyhow::Result<Self> {
        if let Some(dir) = std::env::var_os("DECKARD_DATA_DIR").filter(|d| !d.is_empty()) {
            return Ok(Self::at(dir));
        }
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("HOME is not set, so Deckard has nowhere to keep its data"))?;
        if cfg!(target_os = "macos") {
            return Ok(Self::at(home.join("Library/Application Support/Deckard")));
        }
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        Ok(Self::at(data.join("deckard")))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn database(&self) -> PathBuf {
        self.root.join("inventory.db")
    }

    /// The folder this machine's scan is written to, which the `local` connector reads.
    pub fn local_scan(&self) -> PathBuf {
        self.root.join("local-scan")
    }

    fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn settings(&self) -> Settings {
        std::fs::read(self.settings_file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let tmp = self.root.join("settings.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s).expect("serializable"))?;
        std::fs::rename(tmp, self.settings_file())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    /// The first run's welcome and permissions steps are done: later launches open the list.
    #[serde(default)]
    pub onboarded: bool,
}
