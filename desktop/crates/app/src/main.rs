//! Deckard: find the AI agents on this computer.
//!
//!   deckard                 open the app, or the window of the one already running
//!   deckard --background    start without a window (what launch at login runs)
//!   deckard --self-check    no window: find the bundled scanner, scan this machine, match
//!                           what it found, and print the result. Exits non-zero on any
//!                           failure. Uses a throwaway data folder unless --data-dir is given.
//!   deckard --demo-real     a first run as a new user gets it, in a throwaway folder
//!   deckard --demo-sample   made-up agents from several connectors, nothing scanned
//!   deckard --version
//!
//! `--data-dir DIR` (or DECKARD_DATA_DIR) keeps the app's data somewhere other than the
//! platform's usual place; see `paths`.

mod config_file;
mod demo;
mod engine;
mod fmt;
mod instance;
mod login;
mod notify;
mod paths;
mod pipeline;
mod tray;
mod ui;

use std::process::ExitCode;

use deckard_scanner::Bundle;
use deckard_store::Store;

use crate::paths::Paths;

const USAGE: &str = "usage: deckard [--background] [--self-check] [--data-dir DIR] [--demo-real | --demo-sample] [--version]

  --demo-real     start as a new user would, in a throwaway folder, and scan this computer
  --demo-sample   open on made-up agents from several connectors; nothing is scanned
                  Both leave nothing behind: no launch at login, keys kept in memory only.";

/// What the rest of the process asks of the app: the tray, other launches, the
/// scheduler's threads and notification clicks all send one of these down one channel,
/// which the app drains on its main thread.
#[derive(Debug)]
pub enum Cmd {
    /// Show the window. The token, when another launch passed one, lets it take focus.
    Open { activation_token: Option<String> },
    ScanAll,
    Quit,
    Notice(deckard_core::schedule::Notice),
    /// An OS notification was clicked; carries its tag.
    Clicked(String),
}

fn main() -> ExitCode {
    let mut self_check = false;
    let mut background = false;
    let mut data_dir: Option<std::path::PathBuf> = None;
    let mut demo: Option<demo::Demo> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--self-check" => self_check = true,
            "--background" => background = true,
            "--demo-real" | "--demo-sample" => {
                let asked = if a == "--demo-real" { demo::Demo::Real } else { demo::Demo::Sample };
                if demo.is_some_and(|d| d != asked) {
                    eprintln!("deckard: choose one of --demo-real and --demo-sample\n{USAGE}");
                    return ExitCode::from(2);
                }
                demo = Some(asked);
            }
            "--data-dir" => match args.next() {
                Some(d) => data_dir = Some(d.into()),
                None => {
                    eprintln!("deckard: --data-dir needs a folder\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--version" | "-V" => {
                println!("deckard {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("deckard: unknown argument {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    if self_check {
        return run_self_check(data_dir);
    }
    if let Some(d) = demo {
        if data_dir.is_some() || background {
            eprintln!("deckard: {} makes its own throwaway folder and opens a window: leave out --data-dir and --background", d.flag());
            return ExitCode::from(2);
        }
        return run_demo(d);
    }

    let paths = match data_dir.map(Paths::at).map(Ok).unwrap_or_else(Paths::default_location) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deckard: {e}");
            return ExitCode::FAILURE;
        }
    };

    // One Deckard per data folder: a second launch asks the first to show its window.
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok().filter(|t| !t.is_empty());
    let guard = match instance::claim(paths.root(), if background { None } else { token.as_deref() }) {
        Ok(instance::Launch::First(guard)) => guard,
        Ok(instance::Launch::HandedOff) => {
            if !background {
                eprintln!("[deckard] already running: asked it to show its window");
            }
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("deckard: {e}");
            return ExitCode::FAILURE;
        }
    };

    // The person running the app is the operator: a source with no keys scans as their
    // own cloud login (AWS profile or SSO, Google ADC). See `deckard_core::ambient`.
    deckard_core::ambient::allow_own_identity(true);
    deckard_connectors::register();
    let secrets = std::sync::Arc::new(deckard_secrets::OsSecrets::open(paths.root()));
    let keychain = Keychain { description: secrets.describe(), warning: secrets.warning(), store: secrets };
    ui::run(ui::Launch { paths, guard, keychain, background, demo: None });
    ExitCode::SUCCESS
}

/// Where the app keeps source credentials, and how the Settings screen describes it.
pub struct Keychain {
    pub store: std::sync::Arc<dyn deckard_core::secrets::SecretStore>,
    pub description: String,
    pub warning: Option<String>,
}

fn run_demo(which: demo::Demo) -> ExitCode {
    let (paths, folder) = match demo::prepare(which) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deckard: could not set up the demo: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("[deckard] {}: a throwaway folder at {}, deleted when Deckard quits", which.flag(), folder.path().display());
    #[cfg(unix)]
    demo::remove_on_signal(folder.path());
    let guard = match instance::claim(paths.root(), None) {
        Ok(instance::Launch::First(guard)) => guard,
        Ok(instance::Launch::HandedOff) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("deckard: {e}");
            return ExitCode::FAILURE;
        }
    };
    deckard_core::ambient::allow_own_identity(true);
    deckard_connectors::register();
    let keychain = Keychain {
        store: std::sync::Arc::new(deckard_core::secrets::MemorySecrets::default()),
        description: "memory only, for this demo".into(),
        warning: None,
    };
    ui::run(ui::Launch { paths, guard, keychain, background: false, demo: Some((which, folder)) });
    ExitCode::SUCCESS
}

fn run_self_check(data_dir: Option<std::path::PathBuf>) -> ExitCode {
    let fail = |what: &str, e: &dyn std::fmt::Display| {
        println!("FAIL  {what}: {e}");
        ExitCode::FAILURE
    };
    println!("deckard {}", env!("CARGO_PKG_VERSION"));

    let bundle = match Bundle::locate() {
        Ok(b) => b,
        Err(e) => return fail("bundle", &e),
    };
    println!("ok    runner     {} ({})", bundle.spec_root.display(), bundle.spec_version().unwrap_or_else(|| "unknown version".into()));
    if let Err(e) = bundle.verify() {
        return fail("checksums", &e);
    }
    println!("ok    checksums  the runner matches its SHA256SUMS");
    match std::process::Command::new(&bundle.osqueryi).arg("--version").output() {
        Ok(o) if o.status.success() => {
            println!("ok    osqueryi   {} ({})", bundle.osqueryi.display(), String::from_utf8_lossy(&o.stdout).trim())
        }
        Ok(o) => return fail("osqueryi", &format!("{} exited {}", bundle.osqueryi.display(), o.status)),
        Err(e) => return fail("osqueryi", &format!("{}: {e}", bundle.osqueryi.display())),
    }

    let (_tmp, paths) = match data_dir {
        Some(d) => (None, Paths::at(d)),
        None => match tempfile::Builder::new().prefix("deckard-self-check-").tempdir() {
            Ok(t) => {
                let p = Paths::at(t.path());
                (Some(t), p)
            }
            Err(e) => return fail("data folder", &e),
        },
    };
    println!("..    data       {}", paths.root().display());

    let done = match pipeline::scan_this_machine(&paths, &bundle) {
        Ok(d) => d,
        Err(e) => return fail("scan", &e),
    };
    let r = &done.record;
    if let Some(e) = &r.error {
        return fail("scan", e);
    }
    let blind: Vec<String> = r.blind_spots.iter().map(|(k, v)| format!("{k}={v}")).collect();
    println!(
        "ok    scan       {} in {}, {} rows, blind spots: {}",
        r.state,
        fmt::duration(done.elapsed),
        r.rows.unwrap_or(0),
        if blind.is_empty() { "none".into() } else { blind.join(" ") }
    );
    if let Some(e) = &done.match_error {
        return fail("match", e);
    }
    let store = match Store::open(&paths.database()) {
        Ok(s) => s,
        Err(e) => return fail("inventory", &e),
    };
    let overview = match store.overview(chrono::Utc::now()) {
        Ok(o) => o,
        Err(e) => return fail("inventory", &e),
    };
    println!("ok    match      {} agent(s) published", done.agents.unwrap_or(0));
    for a in overview.agents.iter().filter(|a| a.is_current()) {
        let f = a.facts();
        println!("        {:<28} {:<16} {}", a.name, f.kind.unwrap_or_default(), f.where_);
    }
    println!("PASS");
    ExitCode::SUCCESS
}
