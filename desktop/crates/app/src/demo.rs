//! The two demo modes. Both run in a throwaway data folder that goes when Deckard quits,
//! keep any keys typed in memory only, and never touch launch at login.
//!
//!   --demo-real     the first run as a new user gets it: the welcome, the permissions
//!                   step, then a real scan of this computer.
//!   --demo-sample   straight onto the list, filled from `demo/sample.json`: agents and
//!                   scan outcomes the engine emitted for several connectors (see
//!                   `demo/make_sample.py`), with weeks of made-up history so there are
//!                   new agents, ones no longer reported, a failing source, refused scopes
//!                   and unreadable machines. Nothing scans, so nothing reaches the network.

use std::path::Path;

use anyhow::{Context as _, Result};
use chrono::{DateTime, Duration, Utc};
use deckard_core::Sink as _;
use deckard_core::schedule::{ScanKey, ScanState, ScanStatus};
use deckard_store::{LocalScanRecord, Store};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::paths::{Paths, Settings};
use crate::{engine, pipeline};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Demo {
    Real,
    Sample,
}

impl Demo {
    pub fn flag(self) -> &'static str {
        match self {
            Demo::Real => "--demo-real",
            Demo::Sample => "--demo-sample",
        }
    }
}

/// The demo's data folder, deleted when this is dropped and by [`Folder::remove`].
pub struct Folder(Option<tempfile::TempDir>);

impl Folder {
    pub fn path(&self) -> &Path {
        self.0.as_ref().map(|d| d.path()).unwrap_or(Path::new(""))
    }

    /// Delete it now: quitting may end the process without dropping anything.
    pub fn remove(&mut self) {
        if let Some(d) = self.0.take() {
            let _ = d.close();
        }
    }
}

/// A fresh data folder for `demo`, filled as that demo starts.
pub fn prepare(demo: Demo) -> Result<(Paths, Folder)> {
    let dir = tempfile::Builder::new().prefix("deckard-demo-").tempdir().context("making the demo's data folder")?;
    let paths = Paths::at(dir.path());
    let settings = Settings {
        onboarded: demo == Demo::Sample,
        launch_at_login: false,
        ..Settings::default()
    };
    paths.save_settings(&settings).context("writing the demo's settings")?;
    if demo == Demo::Sample {
        fill(&paths, Utc::now())?;
    }
    Ok((paths, Folder(Some(dir))))
}

/// Delete `folder` if Deckard is stopped from outside (Ctrl+C in its terminal, `kill`, a
/// closed terminal), which skips the app's own quit. Call before any other thread starts,
/// so every thread inherits the blocked signals and this one alone receives them.
#[cfg(unix)]
pub fn remove_on_signal(folder: &Path) {
    let folder = folder.to_path_buf();
    // SAFETY: plain libc signal-set calls on a local set, from the only thread so far.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaddset(&mut set, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::Builder::new()
        .name("demo-signals".into())
        .spawn(move || {
            let mut sig = 0;
            // SAFETY: waits on the set blocked above.
            if unsafe { libc::sigwait(&set, &mut sig) } == 0 {
                let _ = std::fs::remove_dir_all(&folder);
                eprintln!("\n[deckard] demo stopped; deleted {}", folder.display());
                // SAFETY: ends the process at once, as the signal would have.
                unsafe { libc::_exit(128 + sig) };
            }
        })
        .expect("a thread");
}

// ---------------------------------------------------------------- the sample

const SAMPLE: &str = include_str!("../demo/sample.json");

#[derive(Deserialize)]
struct Sample {
    sources: Vec<SampleSource>,
}

#[derive(Deserialize)]
struct SampleSource {
    name: String,
    vendor: String,
    config_name: String,
    fields: Vec<Value>,
    config: Value,
    outcome: Value,
    agents: Vec<SampleAgent>,
    /// MCP servers, as the engine reported them; each has a life like an agent's.
    #[serde(default)]
    mcp_servers: Vec<SampleAgent>,
    #[serde(default)]
    last_scan_fails: Option<Failure>,
}

#[derive(Deserialize)]
struct SampleAgent {
    life: Life,
    agent: Value,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Life {
    Always,
    New,
    Gone,
}

#[derive(Deserialize)]
struct Failure {
    error_code: String,
    error: String,
}

/// How long ago each of a source's four scans ran: the last two are recent enough for an
/// agent first seen in them to count as new (`deckard_store::NEW_DAYS`).
const SCANS_AGO: [Duration; 4] = [Duration::days(20), Duration::days(9), Duration::days(2), Duration::hours(1)];

impl Life {
    fn in_scan(self, scan: usize) -> bool {
        match self {
            Life::Always => true,
            Life::New => scan >= 2,
            Life::Gone => scan < 2,
        }
    }
}

fn sample() -> Sample {
    serde_json::from_str(SAMPLE).expect("demo/sample.json is valid")
}

fn source_id(s: &SampleSource) -> String {
    if s.vendor == pipeline::VENDOR { pipeline::source_id() } else { engine::source_id(&s.vendor, &s.name) }
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Every event of one source's four scans, dated back from `now`.
fn scan_events(s: &SampleSource, order: usize, now: DateTime<Utc>) -> Vec<Value> {
    let id = source_id(s);
    let source = json!({"id": id, "name": s.name, "vendor": s.vendor, "config_name": s.config_name});
    let mut events = Vec::new();
    for (scan, ago) in SCANS_AGO.iter().enumerate() {
        // Stagger the sources a few minutes apart, as a scheduler would.
        let started = now - *ago - Duration::minutes(3 * order as i64);
        let finished = started + Duration::seconds(20 + 7 * order as i64);
        let fails = scan == SCANS_AGO.len() - 1 && s.last_scan_fails.is_some();
        let found: Vec<&SampleAgent> = if fails { Vec::new() } else { s.agents.iter().filter(|a| a.life.in_scan(scan)).collect() };
        for a in &found {
            let mut agent = a.agent.clone();
            agent["last_seen"] = rfc3339(finished).into();
            events.push(json!({
                "event_type": deckard_core::AGENT_EVENT,
                "schema_version": 1,
                "observed_at": rfc3339(finished),
                "source": source,
                "agent": agent,
            }));
        }
        let servers: Vec<&SampleAgent> =
            if fails { Vec::new() } else { s.mcp_servers.iter().filter(|m| m.life.in_scan(scan)).collect() };
        for m in &servers {
            let mut server = m.agent.clone();
            server["last_seen"] = rfc3339(finished).into();
            events.push(json!({
                "event_type": deckard_core::MCP_SERVER_EVENT,
                "schema_version": 1,
                "observed_at": rfc3339(finished),
                "source": source,
                "mcp_server": server,
            }));
        }
        let mut outcome = s.outcome.clone();
        let scan_id = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, format!("deckard-demo:{id}:{scan}").as_bytes()).to_string();
        outcome["scan_id"] = scan_id.clone().into();
        outcome["job_id"] = scan_id.into();
        outcome["started_at"] = rfc3339(started).into();
        outcome["finished_at"] = rfc3339(finished).into();
        outcome["discovery_source_id"] = id.clone().into();
        outcome["records_published"] = (found.len() + servers.len()).into();
        if let (true, Some(f)) = (fails, &s.last_scan_fails) {
            outcome["succeeded"] = false.into();
            outcome["error_code"] = f.error_code.clone().into();
            outcome["error"] = f.error.clone().into();
            outcome["error_count"] = 1.into();
            outcome["batches_published"] = 0.into();
        }
        events.push(json!({
            "event_type": deckard_core::SCAN_OUTCOME_EVENT,
            "schema_version": 1,
            "observed_at": rfc3339(finished),
            "source": source,
            "outcome": outcome,
        }));
    }
    events
}

/// The sample's sources as `discovery.yaml` (written as JSON, which is YAML too), less
/// this computer, which isn't in the file.
fn config(sample: &Sample) -> Value {
    let sources: Vec<Value> = sample
        .sources
        .iter()
        .filter(|s| s.vendor != pipeline::VENDOR)
        .map(|s| json!({"name": s.name, "vendor": s.vendor, "fields": s.fields, "configs": [s.config]}))
        .collect();
    json!({"version": 1, "schedule": {"interval": "6h", "max_concurrent_scans": 2}, "sources": sources})
}

/// Fill a fresh data folder with the sample, as if Deckard had been running for weeks.
pub(crate) fn fill(paths: &Paths, now: DateTime<Utc>) -> Result<()> {
    let sample = sample();
    std::fs::write(paths.config(), serde_json::to_vec_pretty(&config(&sample))?).context("writing the demo's sources")?;
    let mut store = Store::open(&paths.database()).context("opening the demo's inventory")?;
    for (order, s) in sample.sources.iter().enumerate() {
        store.publish(&scan_events(s, order, now)).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let finished = now - SCANS_AGO[3];
    store
        .record_local_scan(&LocalScanRecord {
            started_at: finished - Duration::seconds(6),
            finished_at: finished,
            state: "ok".into(),
            rows: Some(812),
            blind_spots: Vec::new(),
            error: None,
        })
        .context("recording the demo's local scan")?;
    Ok(())
}

/// What the Sources screen shows for each sample source, in place of a scheduler's
/// statuses: its last outcome, and its next scan as if one were due.
pub fn statuses(now: DateTime<Utc>) -> Vec<ScanStatus> {
    sample()
        .sources
        .iter()
        .enumerate()
        .map(|(order, s)| {
            let last = scan_events(s, order, now).into_iter().rev().find(|e| e["event_type"] == deckard_core::SCAN_OUTCOME_EVENT);
            let started = now - SCANS_AGO[3] - Duration::minutes(3 * order as i64);
            ScanStatus {
                key: ScanKey { source_id: source_id(s), config_name: s.config_name.clone() },
                source_name: s.name.clone(),
                vendor: s.vendor.clone(),
                state: ScanState::Waiting { next_at: started + Duration::hours(6) },
                last_outcome: last,
                stopping: false,
                last_started_at: Some(started),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckard_store::AgentStatus;

    #[test]
    fn the_sample_fills_every_part_of_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        let now = Utc::now();
        fill(&paths, now).unwrap();
        let o = Store::open(&paths.database()).unwrap().overview(now).unwrap();
        let s = o.stats();
        let sample = sample();
        let vendors: std::collections::BTreeSet<_> = o.agents.iter().filter_map(|a| a.source.vendor.clone()).collect();
        assert_eq!(vendors.len(), sample.sources.len(), "every connector's agents are in the list: {vendors:?}");
        assert!(s.new > 0 && s.gone > 0, "{s:?}");
        assert_eq!(s.failing_sources, 1, "{s:?}");
        assert!(s.unreadable_machines.unwrap_or(0) > 0, "{s:?}");
        assert!(o.agents.iter().all(|a| a.status != AgentStatus::Unknown));
        let gone = sample.sources.iter().flat_map(|s| &s.agents).filter(|a| a.life == Life::Gone).count();
        assert_eq!(s.gone, gone);
        assert!(o.sources.iter().any(|s| s.last_scan.as_ref().is_some_and(|l| !l.denied_scopes.is_empty())));
        assert!(o.attention(None).len() > 3, "enough to fold \"Needs attention\"");
        assert!(!o.mcp_servers.is_empty() && o.mcp_servers.iter().any(|m| m.is_new), "the MCP tab has servers, one new");
    }

    #[test]
    fn the_sample_config_loads_with_every_source() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path());
        fill(&paths, Utc::now()).unwrap();
        deckard_connectors::register();
        let core = engine::Core {
            config: paths.config(),
            secrets: std::sync::Arc::new(deckard_core::secrets::MemorySecrets::default()),
        };
        let listed = engine::Sources::list(&core).unwrap();
        assert_eq!(listed.len(), sample().sources.len() - 1, "all but this computer");
    }
}
