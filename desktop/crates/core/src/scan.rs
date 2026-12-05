//! One scan, start to finish, and the events it sends.
//!
//! Port of engine 2.1.1161's `standalone/scan.py` (`run_scan`),
//! `job_executors/discovery_scan.py` (`run_source_scan`, `DiscoveryScanOutcome`,
//! `failure_code`) and `standalone/sinks/common.py` and `record_sink.py`: the event
//! contract. Records are built as JSON directly, in the shape arthur-common's pydantic
//! models dump them (`mode="json", exclude_none=True`).
//!
//! A connector is handed a `Publisher`, publishes each batch as it goes, and returns how
//! it ended; `Run::finish` turns that into the outcome event. A batch published before a
//! failure stays published, as the engine's does.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::{
    AGENT_EVENT, Event, MCP_SERVER_EVENT, SCAN_OUTCOME_EVENT, Sink,
    config::Scan,
    coverage::DeviceCoverage,
    time::isoformat_utc,
};

/// `EVENT_SCHEMA_VERSION`.
pub const SCHEMA_VERSION: u32 = 1;

/// What a connector yields: an agent, or an MCP server, which is not one.
#[derive(Debug, Clone)]
pub enum Record {
    Agent(Value),
    McpServer(Value),
}

impl Record {
    pub fn body(&self) -> &Value {
        match self {
            Record::Agent(v) | Record::McpServer(v) => v,
        }
    }
}

/// Why a scan failed, by the Python exception type it stands for: the outcome's
/// `error` is `"{type}: {message}"`.
#[derive(Debug, Clone)]
pub enum ScanError {
    /// An error the vendor call raised, with the HTTP status `failure_code` reads (401
    /// and 403 are told apart) and the vendor's own code. `kind` is the Python type name:
    /// `BedrockError`, `LocalInventoryError`, `ValueError`.
    Vendor {
        kind: &'static str,
        message: String,
        status: Option<u16>,
        code: Option<String>,
    },
    /// `DiscoveryConfigurationError`.
    Configuration(String),
    /// `SinkDeliveryError`, raised while publishing.
    Delivery(String),
    /// `OutputContractError`: a result's columns miss the output contract. The connector
    /// sets the failing check on the outcome (`Publisher::set_output_column_check`).
    Contract(String),
    /// `ScanCancelled`: the scheduler is shutting down, the scan passed `scan_timeout`, or
    /// its source was removed, and the connector stopped at its next safe point.
    Cancelled,
}

/// `ScanCancelled`'s message, as `standalone/scan.py` records it.
pub const CANCELLED_MESSAGE: &str = "The engine is shutting down or the scan ran past scan_timeout; it stopped before \
     reading the whole source.";

impl ScanError {
    /// A vendor-side failure with no HTTP status: `provider_error`.
    pub fn other(kind: &'static str, message: impl Into<String>) -> Self {
        ScanError::Vendor { kind, message: message.into(), status: None, code: None }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            ScanError::Vendor { kind, .. } => kind,
            ScanError::Configuration(_) => "DiscoveryConfigurationError",
            ScanError::Delivery(_) => "SinkDeliveryError",
            ScanError::Contract(_) => "OutputContractError",
            ScanError::Cancelled => "ScanCancelled",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            ScanError::Vendor { message, .. } => message,
            ScanError::Configuration(m) | ScanError::Delivery(m) | ScanError::Contract(m) => m,
            ScanError::Cancelled => CANCELLED_MESSAGE,
        }
    }

    /// `failure_code`, and `PUBLICATION_FAILED` for a failure while publishing.
    pub fn code(&self) -> &'static str {
        match self {
            ScanError::Configuration(_) | ScanError::Contract(_) => "not_configured",
            ScanError::Delivery(_) => "publication_failed",
            ScanError::Cancelled => "cancelled",
            ScanError::Vendor { status: Some(401), .. } => "authentication_failed",
            ScanError::Vendor { status: Some(403), .. } => "permission_denied",
            ScanError::Vendor { .. } => "provider_error",
        }
    }
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.type_name(), self.message())
    }
}

/// What the outcome accumulates while the scan runs.
#[derive(Debug)]
struct Outcome {
    job_id: String,
    started_at: DateTime<Utc>,
    batches_published: usize,
    records_published: usize,
    mcp_servers_published: usize,
    output_column_check: Option<Value>,
    device_coverage: Option<DeviceCoverage>,
    denied_scopes: Vec<Value>,
    /// `failed_records`: events the destination refused one by one.
    failed_records: Vec<Value>,
}

/// Where a connector hands its batches: `StandaloneRecordSink` plus the scan loop's
/// per-batch bookkeeping on the outcome.
pub struct Publisher<'a> {
    scan: &'a Scan,
    sink: &'a mut dyn Sink,
    outcome: Outcome,
    should_stop: Option<&'a (dyn Fn() -> bool + Sync)>,
    cancelled: bool,
}

impl<'a> Publisher<'a> {
    pub fn scan(&self) -> &Scan {
        self.scan
    }

    /// `_cancel_on`: whether the connector should stop at this safe point. The first
    /// time it says so, the scan is recorded as cancelled, so a connector that returns as
    /// though its source had ended is still reported as stopped, not as complete.
    pub fn should_stop(&mut self) -> bool {
        if self.cancelled {
            return true;
        }
        if self.should_stop.is_some_and(|stop| stop()) {
            self.cancelled = true;
            return true;
        }
        false
    }

    /// Hand the publisher the scheduler's stop check (`AcceptsStopCheck.stop_when`).
    pub fn stop_when(&mut self, should_stop: &'a (dyn Fn() -> bool + Sync)) {
        self.should_stop = Some(should_stop);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    /// Send one batch as one event per record. An empty batch is skipped, as the
    /// engine's loop skips one.
    pub fn publish(&mut self, batch: Vec<Record>) -> Result<(), ScanError> {
        if batch.is_empty() {
            return Ok(());
        }
        // `check_batch`: typed records pass by construction.
        self.outcome.output_column_check = Some(json!({
            "outcome": "pass",
            "missing_columns": [],
            "unmapped_columns": [],
            "checked_at": isoformat_utc(Utc::now()),
        }));
        let observed_at = isoformat_utc(Utc::now());
        let events: Vec<Event> = batch
            .iter()
            .map(|record| {
                let (event_type, key) = match record {
                    Record::Agent(_) => (AGENT_EVENT, "agent"),
                    Record::McpServer(_) => (MCP_SERVER_EVENT, "mcp_server"),
                };
                json!({
                    "event_type": event_type,
                    "schema_version": SCHEMA_VERSION,
                    "observed_at": observed_at,
                    "source": source(self.scan),
                    key: record.body(),
                })
            })
            .collect();
        let refused = self.sink.send(&events).map_err(|e| ScanError::Delivery(e.0))?;
        // `StandaloneRecordSink.publish`: a refused event is a failed record, by the
        // external id of the record it carried.
        let refused_at: std::collections::BTreeSet<usize> = refused.iter().map(|r| r.position).collect();
        let servers = batch
            .iter()
            .enumerate()
            .filter(|(i, r)| matches!(r, Record::McpServer(_)) && !refused_at.contains(i))
            .count();
        self.outcome.batches_published += 1;
        self.outcome.records_published += batch.len() - refused_at.len() - servers;
        self.outcome.mcp_servers_published += servers;
        if !refused.is_empty() {
            log::warn!(
                "{} record(s) from source config '{}' could not be resolved to a task; see failed_records on the scan outcome",
                refused.len(),
                self.scan.config_name
            );
        }
        for r in refused {
            let external_id = batch.get(r.position).map(|b| b.body()["external_id"].clone()).unwrap_or(Value::Null);
            self.outcome.failed_records.push(json!({"external_id": external_id, "reason": r.reason, "detail": r.detail}));
        }
        Ok(())
    }

    /// `ReportsDeviceCoverage`: the devices behind the records, set as the scan learns
    /// them so a scan that fails part-way still reports what it read.
    pub fn set_device_coverage(&mut self, coverage: DeviceCoverage) {
        self.outcome.device_coverage = Some(coverage);
    }

    pub fn device_coverage_mut(&mut self) -> Option<&mut DeviceCoverage> {
        self.outcome.device_coverage.as_mut()
    }

    /// The output contract's verdict, when a connector checks a result's columns itself
    /// (the SIEM connectors) and they fail it.
    pub fn set_output_column_check(&mut self, check: Value) {
        self.outcome.output_column_check = Some(check);
    }

    /// `ReportsDeniedScopes`.
    pub fn set_denied_scopes(&mut self, scopes: Vec<Value>) {
        self.outcome.denied_scopes = scopes;
    }
}

fn source(scan: &Scan) -> Value {
    json!({
        "id": scan.source_id,
        "name": scan.source_name,
        "vendor": scan.vendor,
        "config_name": scan.config_name,
    })
}

/// Start one scan of one (source, config). The connector publishes through the
/// returned publisher; `finish` reports how it ended.
pub fn start<'a>(scan: &'a Scan, sink: &'a mut dyn Sink) -> Publisher<'a> {
    Publisher {
        scan,
        sink,
        outcome: Outcome {
            job_id: uuid::Uuid::new_v4().to_string(),
            started_at: Utc::now(),
            batches_published: 0,
            records_published: 0,
            mcp_servers_published: 0,
            output_column_check: None,
            device_coverage: None,
            denied_scopes: Vec::new(),
            failed_records: Vec::new(),
        },
        should_stop: None,
        cancelled: false,
    }
}

/// Close out the scan: build the outcome payload, log it, and send it as the outcome
/// event when `emit_scan_outcomes` is set. Never fails: a failure is the outcome's.
pub fn finish(publisher: Publisher<'_>, result: Result<(), ScanError>, emit_scan_outcomes: bool) -> Value {
    let Publisher { scan, sink, outcome, cancelled, .. } = publisher;
    // A cancellation is recorded when the stop check first fires, before anything the
    // connector raised afterwards: `record_failure` keeps the first error.
    let result = if cancelled { Err(ScanError::Cancelled) } else { result };
    let (error, error_code) = match &result {
        Ok(()) => (None, None),
        Err(e) => {
            let secrets: Vec<&str> = scan.credentials.values().map(String::as_str).collect();
            let error = redact(&e.to_string(), &secrets);
            log::error!(
                "Discovery scan of source config '{}' failed after {} record(s): {}",
                scan.config_name,
                outcome.records_published,
                redact(e.message(), &secrets)
            );
            (Some(error), Some(e.code()))
        }
    };
    let finished_at = Utc::now();
    let payload = json!({
        "event": "discovery_scan_outcome",
        "discovery_source_config_id": scan.config_id,
        "discovery_source_config_name": scan.config_name,
        "discovery_source_id": scan.source_id,
        "vendor": scan.vendor,
        "job_id": outcome.job_id,
        "scan_id": outcome.job_id,
        "lookback_hours": scan.lookback_hours,
        "started_at": isoformat_utc(outcome.started_at),
        "finished_at": isoformat_utc(finished_at),
        "batches_published": outcome.batches_published,
        "records_published": outcome.records_published,
        "mcp_servers_published": outcome.mcp_servers_published,
        "records_failed": outcome.failed_records.len(),
        "failed_records": outcome.failed_records,
        "error_count": usize::from(error.is_some()),
        "error": error,
        "error_code": error_code,
        "output_column_check": outcome.output_column_check,
        "device_coverage": outcome.device_coverage.as_ref().map(DeviceCoverage::to_json),
        "denied_scopes": outcome.denied_scopes,
        "succeeded": error.is_none(),
    });
    log::info!("{payload}");
    if emit_scan_outcomes {
        let event = outcome_event(scan, &payload);
        match sink.send(&[event]) {
            Err(e) => log::error!(
                "Could not send this scan's outcome to the destination; the outcome logged above is the record of it: {e}"
            ),
            Ok(refused) => {
                for r in refused {
                    log::error!(
                        "The destination refused this scan's outcome; the outcome logged above is the record of it: {}: {}",
                        r.reason,
                        r.detail
                    );
                }
            }
        }
    }
    payload
}

/// The `scan_outcome` event for an outcome payload `finish` returned: what is sent to
/// the destination when `emit_scan_outcomes` is set, observed when the scan finished.
pub fn outcome_event(scan: &Scan, payload: &Value) -> Event {
    json!({
        "event_type": SCAN_OUTCOME_EVENT,
        "schema_version": SCHEMA_VERSION,
        "observed_at": payload.get("finished_at").cloned().unwrap_or(Value::Null),
        "source": source(scan),
        "outcome": payload,
    })
}

/// `redact_secrets`, exact matches only: the configured credentials, longest first,
/// four characters or more. NOT PORTED: the regex backstop for run-time tokens, whose
/// lookaheads Rust's `regex` crate cannot express.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut secrets: Vec<&str> = secrets.iter().copied().filter(|s| s.chars().count() >= 4).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.dedup();
    secrets.iter().fold(text.to_string(), |t, s| t.replace(s, "[redacted]"))
}
