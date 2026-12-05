//! The app's side of `deckard_core`'s scheduler and source-editing contracts, in one
//! place: the sink every scan publishes to, the hook that runs this machine's scanner, and
//! the [`Sources`] the Sources screen edits through (a trait, so the screen is testable
//! with a fake).

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;

use deckard_core::schedule::{Notice, Options, PreScan, ScanKey, ScanStatus, Scheduler};
use deckard_core::secrets::SecretStore;
use deckard_core::sources::{self, SourceDraft, SourceError, SourceType, TestResult};
use deckard_core::{Event, Sink, SinkError};
use deckard_store::Store;

use crate::paths::Paths;
use crate::pipeline;

/// Every scan's events go to the local inventory, and to the config's destination when it
/// has one. The inventory is written first, so a destination that refuses never costs the
/// app its own record; the destination's refusal is still the scan's error, as the
/// engine's would be.
pub struct FanOut {
    store: Store,
    remote: Option<Box<dyn Sink>>,
}

impl FanOut {
    pub fn new(store: Store, remote: Option<Box<dyn Sink>>) -> Self {
        Self { store, remote }
    }
}

impl Sink for FanOut {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        self.send(events).map(|_| ())
    }

    /// The store first, always; then the destination, whose refusals and failure are
    /// the scan's, as the engine's would be.
    fn send(&mut self, events: &[Event]) -> Result<Vec<deckard_core::Refused>, SinkError> {
        let local = self.store.publish(events);
        let remote = match &mut self.remote {
            Some(r) => r.send(events),
            None => Ok(Vec::new()),
        };
        local.and(remote)
    }
}

/// The destination named in the config, if it has one. The app's own config has none
/// until the user adds one; an unreadable config is the scheduler's to report, and a
/// destination that cannot be built (a certificate that will not load) is logged and
/// left out, so the local store still gets every scan.
fn remote_destination(paths: &Paths, secrets: &dyn SecretStore) -> Option<Box<dyn Sink>> {
    let config =
        deckard_core::config::load_with(&paths.config(), &deckard_core::registry::sensitive_fields, Some(secrets)).ok()??;
    let destination = config.destination?;
    match deckard_core::sinks::build(&destination) {
        Ok(sink) => Some(sink),
        Err(e) => {
            eprintln!("The {} destination cannot be used, so scans go to this machine's inventory only: {e}", destination.type_name());
            None
        }
    }
}

/// Start scanning everything in the app's config.
pub fn start_scheduler(
    paths: &Paths,
    secrets: Arc<dyn SecretStore>,
    notices: Sender<Notice>,
) -> Result<Scheduler, String> {
    crate::config_file::ensure(paths).map_err(|e| format!("could not write {}: {e}", paths.config().display()))?;
    let store = Store::open(&paths.database()).map_err(|e| e.to_string())?;
    let sink = FanOut::new(store, remote_destination(paths, secrets.as_ref()));
    let scanner_paths = paths.clone();
    let local: PreScan = Arc::new(move |_key: &ScanKey| pipeline::run_scanner(&scanner_paths).map(|_| ()));
    Scheduler::start(Options {
        config_path: paths.config(),
        sink: Box::new(sink),
        secrets,
        notices,
        pre_scan: vec![(pipeline::VENDOR.to_string(), local)],
    })
    .map_err(|e| e.0)
}

/// What the Sources screen reads and writes. [`Core`] is the real one.
pub trait Sources: Send + Sync {
    fn types(&self) -> Vec<SourceType>;
    fn list(&self) -> Result<Vec<SourceDraft>, SourceError>;
    fn add(&self, draft: &SourceDraft) -> Result<String, SourceError>;
    fn update(&self, source_id: &str, draft: &SourceDraft) -> Result<(), SourceError>;
    fn remove(&self, source_id: &str) -> Result<(), SourceError>;
    /// Blocking: call it off the UI thread.
    fn test(&self, draft: &SourceDraft, existing_source_id: Option<&str>) -> TestResult;
}

/// The sources in the app's config, with credentials in the OS keychain.
pub struct Core {
    pub config: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
}

impl Sources for Core {
    fn types(&self) -> Vec<SourceType> {
        sources::source_types()
    }
    fn list(&self) -> Result<Vec<SourceDraft>, SourceError> {
        sources::list(&self.config)
    }
    fn add(&self, draft: &SourceDraft) -> Result<String, SourceError> {
        sources::add(&self.config, draft, self.secrets.as_ref())
    }
    fn update(&self, source_id: &str, draft: &SourceDraft) -> Result<(), SourceError> {
        sources::update(&self.config, source_id, draft, self.secrets.as_ref())
    }
    fn remove(&self, source_id: &str) -> Result<(), SourceError> {
        sources::remove(&self.config, source_id, self.secrets.as_ref())
    }
    fn test(&self, draft: &SourceDraft, existing_source_id: Option<&str>) -> TestResult {
        sources::test(draft, existing_source_id, self.secrets.as_ref())
    }
}

/// A source's id, as the engine mints it from its vendor and name.
pub fn source_id(vendor: &str, name: &str) -> String {
    deckard_core::config::source_id(vendor, name)
}

/// The statuses for one source, from everything the scheduler reports.
pub fn statuses_of<'a>(all: &'a [ScanStatus], source_id: &str) -> impl Iterator<Item = &'a ScanStatus> {
    all.iter().filter(move |s| s.key.source_id == source_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckard_core::SinkError;

    struct Refuses;
    impl Sink for Refuses {
        fn publish(&mut self, _: &[Event]) -> Result<(), SinkError> {
            Err(SinkError("webhook example.test refused".into()))
        }
    }

    #[test]
    fn the_inventory_keeps_what_a_refusing_destination_refused() {
        let mut sink = FanOut::new(Store::open_in_memory().unwrap(), Some(Box::new(Refuses)));
        let e = serde_json::json!({"event_type": "arthur.discovery.agent", "observed_at": "2026-12-05T00:00:00Z",
            "source": {"id": "s"}, "agent": {"external_id": "a", "name": "A"}});
        let err = sink.publish(&[e]).unwrap_err();
        assert!(err.0.contains("refused"));
        assert_eq!(sink.store.event_count().unwrap(), 1);
    }

    #[test]
    fn the_local_source_id_is_the_engines() {
        assert_eq!(source_id("local", "this-machine"), crate::pipeline::source_id());
    }
}
