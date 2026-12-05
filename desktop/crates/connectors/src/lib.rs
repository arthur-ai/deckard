//! Discovery connectors, ported from engine 2.1.1161's `discovery/`: what
//! `discovery.standalone_connectors()` registers, as far as this build has them.

pub mod aws_bedrock;
pub mod aws_credentials;
pub mod endpoint {
    //! What every endpoint source shares: the payload, and turning it into records.
    pub mod envelope;
    pub mod records;
}
pub mod local;

use deckard_core::{Sink, config::Scan, scan::ScanError};
use serde_json::Value;

/// The keys a vendor's connector reads as credentials, or None for a vendor this build
/// has no connector for: what `config::load` splits a source's fields by.
pub fn sensitive_fields(vendor: &str) -> Option<&'static [&'static str]> {
    match vendor {
        aws_bedrock::VENDOR => Some(aws_credentials::SENSITIVE_FIELDS),
        local::VENDOR => Some(local::SENSITIVE_FIELDS),
        _ => None,
    }
}

/// Run one (source, config) to its outcome, publishing its records and then, when
/// `emit_scan_outcomes`, its outcome event. Returns the outcome payload. Blocking; call
/// it outside any async runtime.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool) -> Value {
    match scan.vendor.as_str() {
        aws_bedrock::VENDOR => aws_bedrock::run_scan(scan, sink, emit_scan_outcomes),
        local::VENDOR => local::run_scan(scan, sink, emit_scan_outcomes),
        other => {
            let publisher = deckard_core::scan::start(scan, sink);
            let error = ScanError::Configuration(format!("No discovery connector is registered for vendor '{other}'"));
            deckard_core::scan::finish(publisher, Err(error), emit_scan_outcomes)
        }
    }
}
