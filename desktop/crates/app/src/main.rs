//! Deckard: find the AI agents on this computer.
//!
//!   deckard                 open the app
//!   deckard --self-check    no window: find the bundled scanner, scan this machine, match
//!                           what it found, and print the result. Exits non-zero on any
//!                           failure. Uses a throwaway data folder unless --data-dir is given.
//!   deckard --version
//!
//! `--data-dir DIR` (or DECKARD_DATA_DIR) keeps the app's data somewhere other than the
//! platform's usual place; see `paths`.

mod fmt;
mod paths;
mod pipeline;
mod ui;

use std::process::ExitCode;

use deckard_scanner::Bundle;
use deckard_store::Store;

use crate::paths::Paths;

const USAGE: &str = "usage: deckard [--self-check] [--data-dir DIR] [--version]";

fn main() -> ExitCode {
    let mut self_check = false;
    let mut data_dir: Option<std::path::PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--self-check" => self_check = true,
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

    let paths = match data_dir.map(Paths::at).map(Ok).unwrap_or_else(Paths::default_location) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("deckard: {e}");
            return ExitCode::FAILURE;
        }
    };
    ui::run(paths);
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
