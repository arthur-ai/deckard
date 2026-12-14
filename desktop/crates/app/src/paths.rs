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

    /// The discovery config the app owns: this machine's `local` source plus whatever the
    /// user adds. The scheduler watches it.
    pub fn config(&self) -> PathBuf {
        self.root.join("discovery.yaml")
    }

    /// A device id minted for a machine whose OS gives none; see `deckard_scanner::Machine`.
    pub fn device_id_file(&self) -> PathBuf {
        self.root.join("device-id")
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The first run's welcome and permissions steps are done: later launches open the list.
    #[serde(default)]
    pub onboarded: bool,
    /// Closing the window keeps Deckard scanning, with its icon in the tray.
    #[serde(default = "yes")]
    pub keep_in_background: bool,
    /// Start Deckard, in the background, when this user logs in.
    #[serde(default = "yes")]
    pub launch_at_login: bool,
    /// Alert when a scan finds an agent its source never reported before.
    #[serde(default = "yes")]
    pub notify_new_agents: bool,
    /// Alert when a scan finds an MCP server its source never reported before, and say so
    /// when it takes requests with no authentication.
    #[serde(default = "yes")]
    pub notify_new_mcp_servers: bool,
    /// Alert when a scan fails.
    #[serde(default)]
    pub notify_failing_scans: bool,
    /// Alert when a scan couldn't look somewhere: refused scopes, unreadable machines,
    /// parts of this machine the scanner couldn't read.
    #[serde(default)]
    pub notify_blind_spots: bool,
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarded: false,
            keep_in_background: true,
            launch_at_login: true,
            notify_new_agents: true,
            notify_new_mcp_servers: true,
            notify_failing_scans: false,
            notify_blind_spots: false,
        }
    }
}
