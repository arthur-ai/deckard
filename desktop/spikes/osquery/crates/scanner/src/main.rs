//! `scanner [--out DIR] [--timeout SECS] [--resources DIR]`
//!
//! Scans this machine with the bundled osquery and spec runner, writes the `local`
//! source's folder, and prints what it found. `--resources` stands in for the app
//! bundle's resources folder; without it the bundle is looked for beside the executable.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use scanner::{Bundle, Options, INVENTORY_FILE};

fn main() -> ExitCode {
    let mut out = PathBuf::from("local-scan");
    let mut opts = Options::default();
    let mut resources: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out = args.next().map(PathBuf::from).expect("--out needs a folder"),
            "--timeout" => {
                let s: u64 = args.next().and_then(|v| v.parse().ok()).expect("--timeout needs seconds");
                opts.timeout = Duration::from_secs(s);
            }
            "--resources" => resources = args.next().map(PathBuf::from),
            other => {
                eprintln!("scanner: unknown argument {other}");
                return ExitCode::from(2);
            }
        }
    }

    let bundle = match resources {
        Some(r) => Bundle::at(&r),
        None => match Bundle::locate() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("scanner: {e}");
                return ExitCode::FAILURE;
            }
        },
    };

    println!("spec      {}", bundle.spec_version().unwrap_or_else(|| "unknown".into()));
    println!("osqueryi  {}", bundle.osqueryi.display());
    let scan = match scanner::scan(&bundle, &out, &opts) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("scanner: {e}");
            return ExitCode::FAILURE;
        }
    };

    println!("machine   {} ({}, {}) id {}", scan.machine.hostname, scan.machine.platform, scan.machine.os_version, scan.machine.device_id);
    println!("scanned   {:.1}s, peak child RSS {} MiB", scan.elapsed.as_secs_f64(), scan.peak_child_rss_kib / 1024);
    println!("status    {} at {}, {} rows", scan.status.state, scan.status.at, scan.rows.len());
    let blind: Vec<String> = scan.status.blind_spots().map(|(k, v)| format!("{k}={v}")).collect();
    println!("blind     {}", if blind.is_empty() { "none".to_string() } else { blind.join(" ") });
    let kinds: Vec<String> = scan.kinds().iter().map(|(k, n)| format!("{k}={n}")).collect();
    println!("kinds     {}", kinds.join(" "));
    match scanner::names(&bundle, &out.join(INVENTORY_FILE)) {
        Ok(line) => println!("agents    {line}"),
        Err(e) => println!("agents    (could not match: {e})"),
    }
    println!("wrote     {}", out.display());
    ExitCode::SUCCESS
}
