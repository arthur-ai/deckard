//! Discovery connectors, ported from engine 2.1.1161's `discovery/`: what
//! `discovery.standalone_connectors()` registers, as far as this build has them.

pub mod aws_bedrock;
pub mod aws_containers;
pub mod aws_credentials;
pub mod gcp_containers;
pub mod gcp_credentials;
pub mod gcp_vertex;
pub mod google_http;
pub mod kube;
pub mod endpoint {
    //! What every endpoint source shares: the payload, and turning it into records.
    pub mod envelope;
    pub mod records;
    pub mod scope;
}
pub mod cloud {
    //! What every cloud whose VMs carry the collector's payload shares.
    pub mod vm_inventory;
}
pub mod ec2;
pub mod jamf;
pub mod gce;
pub mod local;
pub mod cloudwatch_logs;
pub mod network;
pub mod siem;
pub mod splunk;
pub mod elastic_security;
pub mod gcp_logging;
pub mod vercel_ai;

use std::sync::Arc;

use deckard_core::{Sink, config::Scan, registry::StopCheck, scan::ScanError};
use serde_json::Value;

/// The keys a vendor's connector reads as credentials, or None for a vendor this build
/// has no connector for: what `config::load` splits a source's fields by.
pub fn sensitive_fields(vendor: &str) -> Option<&'static [&'static str]> {
    match vendor {
        aws_bedrock::VENDOR => Some(aws_credentials::SENSITIVE_FIELDS),
        aws_containers::VENDOR => Some(aws_containers::SENSITIVE_FIELDS),
        gcp_vertex::VENDOR => Some(gcp_vertex::SENSITIVE_FIELDS),
        gcp_containers::VENDOR => Some(gcp_containers::SENSITIVE_FIELDS),
        local::VENDOR => Some(local::SENSITIVE_FIELDS),
        cloudwatch_logs::VENDOR => Some(cloudwatch_logs::SENSITIVE_FIELDS),
        gcp_logging::VENDOR => Some(gcp_logging::SENSITIVE_FIELDS),
        splunk::VENDOR => Some(splunk::SENSITIVE_FIELDS),
        elastic_security::VENDOR => Some(elastic_security::SENSITIVE_FIELDS),
        ec2::VENDOR => Some(ec2::SENSITIVE_FIELDS),
        jamf::VENDOR => Some(jamf::SENSITIVE_FIELDS),
        gce::VENDOR => Some(gce::SENSITIVE_FIELDS),
        vercel_ai::VENDOR => Some(vercel_ai::SENSITIVE_FIELDS),
        _ => None,
    }
}

/// Run one (source, config) to its outcome, publishing its records and then, when
/// `emit_scan_outcomes`, its outcome event. Returns the outcome payload. Blocking; call
/// it outside any async runtime.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool) -> Value {
    run_scan_until(scan, sink, emit_scan_outcomes, None)
}

/// `run_scan`, stopping at the connector's next safe point once `should_stop` says so
/// (the scan is then reported as cancelled).
pub fn run_scan_until(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool, should_stop: Option<StopCheck<'_>>) -> Value {
    match scan.vendor.as_str() {
        aws_bedrock::VENDOR => aws_bedrock::run_scan_until(scan, sink, emit_scan_outcomes, should_stop),
        aws_containers::VENDOR => aws_containers::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        gcp_vertex::VENDOR => gcp_vertex::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        gcp_containers::VENDOR => gcp_containers::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        local::VENDOR => local::run_scan(scan, sink, emit_scan_outcomes),
        cloudwatch_logs::VENDOR => cloudwatch_logs::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        gcp_logging::VENDOR => gcp_logging::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        splunk::VENDOR => splunk::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        elastic_security::VENDOR => elastic_security::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        ec2::VENDOR => ec2::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        jamf::VENDOR => jamf::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        gce::VENDOR => gce::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        vercel_ai::VENDOR => vercel_ai::run_scan(scan, sink, emit_scan_outcomes, should_stop),
        other => {
            let publisher = deckard_core::scan::start(scan, sink);
            let error = ScanError::Configuration(format!("No discovery connector is registered for vendor '{other}'"));
            deckard_core::scan::finish(publisher, Err(error), emit_scan_outcomes)
        }
    }
}

/// This build's connectors, as the scheduler and Test Connection run them.
struct Connectors;

impl deckard_core::registry::Connectors for Connectors {
    fn sensitive_fields(&self, vendor: &str) -> Option<&'static [&'static str]> {
        sensitive_fields(vendor)
    }

    fn run(&self, scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool, should_stop: StopCheck<'_>) -> Value {
        run_scan_until(scan, sink, emit_scan_outcomes, Some(should_stop))
    }
}

/// Register this build's connectors with `deckard_core::registry`, once at startup,
/// before `Scheduler::start` or `sources::test`.
pub fn register() {
    deckard_core::registry::register(Arc::new(Connectors));
}
