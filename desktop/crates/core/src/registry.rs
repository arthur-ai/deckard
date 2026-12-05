//! The connectors this build can run: `discovery.standalone_connectors()`.
//!
//! Core cannot depend on the connectors crate (it depends on core), so the connectors
//! register themselves here once, at startup, and the scheduler and Test Connection run
//! them through it:
//!
//! ```text
//! deckard_connectors::register();
//! ```
//!
//! `Scheduler::start` and `sources::test` fail with a message saying so if nothing has
//! been registered.

use std::sync::{Arc, OnceLock, RwLock};

use serde_json::Value;

use crate::{Sink, config::Scan};

/// A stop check: true once the scan should stop at its connector's next safe point.
pub type StopCheck<'a> = &'a (dyn Fn() -> bool + Sync);

pub trait Connectors: Send + Sync {
    /// The keys `vendor`'s connector reads as credentials, or None when this build has
    /// no connector for it (`SENSITIVE_FIELDS`).
    fn sensitive_fields(&self, vendor: &str) -> Option<&'static [&'static str]>;

    /// Run one (source, config) to its outcome, publishing its records and then, when
    /// `emit_scan_outcomes`, its outcome event; returns the outcome payload. Blocking,
    /// and never panics: a failure is the outcome's.
    fn run(&self, scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool, should_stop: StopCheck<'_>) -> Value;
}

fn slot() -> &'static RwLock<Option<Arc<dyn Connectors>>> {
    static SLOT: OnceLock<RwLock<Option<Arc<dyn Connectors>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(None))
}

/// Register this build's connectors. A later call replaces an earlier one.
pub fn register(connectors: Arc<dyn Connectors>) {
    *slot().write().unwrap_or_else(|e| e.into_inner()) = Some(connectors);
}

pub fn get() -> Option<Arc<dyn Connectors>> {
    slot().read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) const NOT_REGISTERED: &str =
    "no discovery connectors are registered: call deckard_connectors::register() at startup";

/// The sensitive fields `vendor` declares, through the registered connectors.
pub fn sensitive_fields(vendor: &str) -> Option<&'static [&'static str]> {
    get().and_then(|c| c.sensitive_fields(vendor))
}

/// The connectors the core crate's own tests run: one for every test, since the registry
/// is the process's.
#[cfg(test)]
pub(crate) fn register_for_tests() {
    use serde_json::json;
    struct Fake;
    impl Connectors for Fake {
        fn sensitive_fields(&self, vendor: &str) -> Option<&'static [&'static str]> {
            match vendor {
                "aws_bedrock" => Some(&["access_key_id", "secret_access_key"]),
                "gcp_vertex" => Some(&["service_account_key"]),
                "local" => Some(&[]),
                _ => None,
            }
        }
        fn run(&self, scan: &Scan, sink: &mut dyn Sink, emit: bool, stop: StopCheck<'_>) -> Value {
            let mut publisher = crate::scan::start(scan, sink);
            publisher.stop_when(stop);
            let key = scan.credentials.get("secret_access_key").cloned().unwrap_or_default();
            let result = if key == "wrong" {
                Err(crate::scan::ScanError::Vendor {
                    kind: "BedrockError",
                    message: format!("denied for key {key}"),
                    status: Some(401),
                    code: None,
                })
            } else {
                for i in 0..50 {
                    if publisher.should_stop() {
                        break;
                    }
                    let record = crate::scan::Record::Agent(json!({"name": format!("agent {i}"), "note": key}));
                    publisher.publish(vec![record]).unwrap();
                }
                Ok(())
            };
            crate::scan::finish(publisher, result, emit)
        }
    }
    register(Arc::new(Fake));
}
