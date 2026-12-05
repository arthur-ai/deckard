//! Deckard's discovery, headless: runs every (source, config) in a `discovery.yaml` once
//! and sends what each finds to the configured destination, as the engine's standalone
//! mode does on its first tick.
//!
//!     deckard-headless --once --config discovery.yaml
//!
//! Connectors: `local`, `aws_bedrock` and `gcp_vertex`. Destination: a webhook. The
//! harness diffs what this sends against the engine image.

use anyhow::{Context, Result, bail};
use deckard_core::webhook::Webhook;

/// Log lines to stderr, `LEVEL target: message`. `DECKARD_LOG=debug` for more.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("{} {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

fn main() -> Result<()> {
    let level = std::env::var("DECKARD_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(log::LevelFilter::Info);
    log::set_logger(&Stderr).map(|()| log::set_max_level(level)).ok();

    let mut path = None;
    let mut once = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => path = Some(args.next().context("--config needs a path")?),
            "--once" => once = true,
            other => bail!("unknown argument {other}"),
        }
    }
    if !once {
        bail!("only --once is implemented: there is no schedule yet");
    }
    let path = path.context("--config is required")?;
    deckard_connectors::register();
    let Some(config) = deckard_core::config::load(std::path::Path::new(&path), &deckard_connectors::sensitive_fields)?
    else {
        log::info!("discovery is disabled in {path}");
        return Ok(());
    };
    let mut sink = Webhook::new(&config.destination);
    for scan in &config.scans {
        deckard_connectors::run_scan(scan, &mut sink, config.emit_scan_outcomes);
    }
    Ok(())
}
