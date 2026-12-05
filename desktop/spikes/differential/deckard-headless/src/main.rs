//! Deckard's discovery, headless: runs every (source, config) in a `discovery.yaml`
//! once and sends what each finds to the configured destination.
//!
//!     deckard-headless --once --config discovery.yaml
//!
//! A spike: one connector (aws_bedrock), one destination (webhook), no schedule. It
//! exists to be diffed against the engine by the harness beside it.

mod config;
mod connectors;
mod scan;
mod sink;

use anyhow::{Context, Result, bail};

#[tokio::main]
async fn main() -> Result<()> {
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
        bail!("only --once is implemented: this spike has no schedule");
    }
    let path = path.context("--config is required")?;
    let Some(config) = config::load(std::path::Path::new(&path))? else {
        eprintln!("discovery is disabled in {path}");
        return Ok(());
    };
    let sink = sink::Sink::new(&config.destination)?;
    for scan in &config.scans {
        scan::run(scan, &sink, config.emit_scan_outcomes).await;
    }
    Ok(())
}
