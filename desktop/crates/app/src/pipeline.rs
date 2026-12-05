//! Scanning this machine, start to finish: the bundled scanner writes the `local` source's
//! folder, the `local` connector reads it and publishes what it matched into the store,
//! and the run itself is recorded so its blind spots can be shown.
//!
//! Blocking: call it off the UI thread.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use chrono::{DateTime, Utc};
use deckard_connectors::local::{self, LocalScan};
use deckard_core::{Event, Sink, SinkError, AGENT_EVENT, SCAN_OUTCOME_EVENT};
use deckard_scanner::{Bundle, Options};
use deckard_store::{LocalScanRecord, Store};

use crate::paths::Paths;

/// The built-in source for this machine, named as the Compose setup names it, so its
/// events carry the same `source.id` the engine gives it there.
pub const SOURCE_NAME: &str = "this-machine";
pub const CONFIG_NAME: &str = "inventory";
pub const VENDOR: &str = "local";

/// The engine's namespace for source and config ids (`standalone/discovery_config.py`).
const ID_NAMESPACE: uuid::Uuid = uuid::uuid!("fb04595b-0284-4c6d-af3c-57dd3e1c5c0e");

/// The source id the engine derives for a source: uuid5 of `vendor:name`.
pub fn source_id() -> String {
    uuid::Uuid::new_v5(&ID_NAMESPACE, format!("{VENDOR}:{SOURCE_NAME}").as_bytes()).to_string()
}

/// How one scan of this machine went.
#[derive(Debug, Clone)]
pub struct Finished {
    pub record: LocalScanRecord,
    pub elapsed: Duration,
    /// Agents the connector published; `None` when it didn't run.
    pub agents: Option<usize>,
    /// Why matching failed, when the scanner succeeded but the connector did not.
    pub match_error: Option<String>,
}

impl Finished {
    /// The reason to show, if the scan as a whole failed.
    #[allow(dead_code)]
    pub fn error(&self) -> Option<&str> {
        self.record.error.as_deref().or(self.match_error.as_deref())
    }
}

/// Counts what passes through to the store, and keeps the scan's outcome.
struct Counting<'a> {
    store: &'a mut Store,
    agents: usize,
    outcome: Option<Event>,
}

impl Sink for Counting<'_> {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        self.store.publish(events)?;
        for e in events {
            match e.get("event_type").and_then(|v| v.as_str()) {
                Some(AGENT_EVENT) => self.agents += 1,
                Some(SCAN_OUTCOME_EVENT) => self.outcome = Some(e.clone()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Run the bundled scanner into the `local` source's folder and record the run, without
/// reading the folder. What the scheduler's pre-scan hook runs before every `local` scan:
/// `Err` (with the reason) fails that scan, so a failed run never has the connector read
/// the previous scan's folder as if it were new.
pub fn run_scanner(paths: &Paths) -> Result<LocalScanRecord, String> {
    let bundle = Bundle::locate().map_err(|e| e.to_string())?;
    let mut store = Store::open(&paths.database()).map_err(|e| e.to_string())?;
    let started = Utc::now();
    let scanned = deckard_scanner::scan(&bundle, &paths.local_scan(), &scanner_options(paths));
    let record = record_of(&scanned, started, Utc::now());
    store.record_local_scan(&record).map_err(|e| e.to_string())?;
    match &record.error {
        Some(e) => Err(format!("This computer's scanner failed: {e}")),
        None => Ok(record),
    }
}

fn scanner_options(paths: &Paths) -> Options {
    Options { fallback_device_id: Some(paths.device_id_file()), ..Options::default() }
}

fn record_of(
    scanned: &Result<deckard_scanner::Scan, deckard_scanner::ScanError>,
    started: DateTime<Utc>,
    finished_at: DateTime<Utc>,
) -> LocalScanRecord {
    match scanned {
        Ok(s) => LocalScanRecord {
            started_at: started,
            finished_at,
            state: s.status.state.clone(),
            rows: Some(s.rows.len() as u64),
            blind_spots: s.status.blind_spots().map(|(k, v)| (k.clone(), v.clone())).collect(),
            error: None,
        },
        Err(e) => LocalScanRecord {
            started_at: started,
            finished_at,
            state: "failed".into(),
            rows: None,
            blind_spots: Vec::new(),
            error: Some(e.to_string()),
        },
    }
}

/// Scan this machine into `paths`, with the bundle the app ships, and match it: what
/// `--self-check` runs, without the scheduler.
pub fn scan_this_machine(paths: &Paths, bundle: &Bundle) -> anyhow::Result<Finished> {
    let mut store = Store::open(&paths.database())?;
    let started = Utc::now();
    let clock = std::time::Instant::now();
    let opts = scanner_options(paths);
    let scanned = deckard_scanner::scan(bundle, &paths.local_scan(), &opts);
    let finished_at: DateTime<Utc> = Utc::now();

    let record = record_of(&scanned, started, finished_at);
    store.record_local_scan(&record)?;

    // A failed scan leaves the previous folder in place. Reading it again would report
    // the old scan's agents as seen now, so the connector runs only on a fresh one.
    let (agents, match_error) = if scanned.is_ok() { publish(paths, &mut store) } else { (None, None) };

    Ok(Finished { record, elapsed: clock.elapsed(), agents, match_error })
}

fn publish(paths: &Paths, store: &mut Store) -> (Option<usize>, Option<String>) {
    let mut sink = Counting { store, agents: 0, outcome: None };

    #[cfg(feature = "dev-replay")]
    if let Some(file) = std::env::var_os("DECKARD_REPLAY_EVENTS") {
        return match replay(std::path::Path::new(&file), &mut sink) {
            Ok(()) => (Some(sink.agents), None),
            Err(e) => (None, Some(format!("replaying {}: {e}", std::path::Path::new(&file).display()))),
        };
    }

    let scan = LocalScan {
        source_id: source_id(),
        source_name: SOURCE_NAME.into(),
        config_name: CONFIG_NAME.into(),
        folder: paths.local_scan(),
    };
    let ran = catch_unwind(AssertUnwindSafe(|| local::run(&scan, &mut sink)));
    if ran.is_err() {
        return (None, Some("Deckard could not match what the scan found against its agent catalog (the local connector stopped unexpectedly)".into()));
    }
    // The connector reports its own failures in the outcome it publishes.
    let failed = sink.outcome.as_ref().and_then(|o| {
        let outcome = o.get("outcome")?;
        (outcome.get("succeeded")?.as_bool() == Some(false))
            .then(|| outcome.get("error").and_then(|e| e.as_str()).unwrap_or("matching failed").to_string())
    });
    match failed {
        Some(error) => (Some(sink.agents), Some(error)),
        None => (Some(sink.agents), None),
    }
}

/// Publish a file of engine events as if they were this scan's: every event dated now.
#[cfg(feature = "dev-replay")]
fn replay(file: &std::path::Path, sink: &mut Counting<'_>) -> anyhow::Result<()> {
    let mut events: Vec<Event> = serde_json::from_slice(&std::fs::read(file)?)?;
    let now = Utc::now().to_rfc3339();
    for e in &mut events {
        e["observed_at"] = now.clone().into();
        if let Some(o) = e.get_mut("outcome") {
            o["started_at"] = now.clone().into();
            o["finished_at"] = now.clone().into();
        }
    }
    sink.publish(&events)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_id_is_the_engines() {
        // What the engine image's `local` source named `this-machine` sends.
        assert_eq!(source_id(), "72919bbd-d63e-5fee-8d96-4395505538bd");
    }
}
