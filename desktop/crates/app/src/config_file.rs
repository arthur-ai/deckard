//! The `discovery.yaml` the app owns, in its data folder.
//!
//! The engine's own format (`ml-engine/docs/standalone-discovery.md`), so a config can move
//! between the app and the container. The app writes it once, with this machine's `local`
//! source; after that the Sources screen edits it through `deckard_core::sources`, and the
//! scheduler watches it. It has no `destination` until the user adds one: every scan goes
//! to the local inventory regardless.

use std::path::Path;

use crate::paths::Paths;
use crate::pipeline::{CONFIG_NAME, SOURCE_NAME, VENDOR};

/// How often each source is scanned, unless the config says otherwise.
pub const DEFAULT_INTERVAL: &str = "1h";

/// The config a first run starts from.
pub fn default_config(local_scan: &Path) -> String {
    format!(
        "# Deckard's discovery config. Edit sources in the app (Sources); the app applies\n\
         # changes as soon as they're saved. Format: the Arthur Engine's standalone discovery.\n\
         version: 1\n\
         enabled: true\n\
         schedule:\n\
         \x20 interval: {DEFAULT_INTERVAL}\n\
         \x20 run_on_start: true\n\
         \x20 max_concurrent_scans: 2\n\
         sources:\n\
         \x20 - name: {SOURCE_NAME}\n\
         \x20   vendor: {VENDOR}\n\
         \x20   fields:\n\
         \x20     - {{key: inventory_dir, value: {dir}}}\n\
         \x20   configs:\n\
         \x20     - name: {CONFIG_NAME}\n\
         \x20       query: \"\"\n\
         \x20       query_language: none\n\
         \x20       lookback_window_seconds: 604800\n\
         emit_scan_outcomes: true\n",
        dir = yaml_string(&local_scan.display().to_string()),
    )
}

/// A YAML double-quoted scalar.
fn yaml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Write the default config unless one is there.
pub fn ensure(paths: &Paths) -> std::io::Result<()> {
    let path = paths.config();
    if path.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(paths.root())?;
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, default_config(&paths.local_scan()))?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_config_is_written_once_and_names_this_machine() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("data \"x\""));
        ensure(&paths).unwrap();
        let text = std::fs::read_to_string(paths.config()).unwrap();
        assert!(text.contains("vendor: local"));
        assert!(text.contains("name: this-machine"));
        assert!(text.contains("inventory_dir, value: \""));
        assert!(text.contains("data \\\"x\\\"/local-scan"), "{text}");
        std::fs::write(paths.config(), "kept").unwrap();
        ensure(&paths).unwrap();
        assert_eq!(std::fs::read_to_string(paths.config()).unwrap(), "kept", "an existing config is the user's");
    }
}
