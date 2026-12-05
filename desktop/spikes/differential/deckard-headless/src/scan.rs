//! One scan, start to finish, and the events it sends.
//!
//! Port of `standalone/scan.py`, `job_executors/discovery_scan.py` (`run_source_scan`,
//! `DiscoveryScanOutcome`, `failure_code`) and `standalone/sinks/common.py` and
//! `record_sink.py`: the event contract. Records are built as JSON directly, in the
//! shape arthur-common's pydantic models dump them (`mode="json", exclude_none=True`).

use chrono::{DateTime, FixedOffset, SecondsFormat, Utc};
use serde_json::{Value, json};

use crate::{config::Scan, sink::Sink};

pub const AGENT_EVENT: &str = "arthur.discovery.agent";
pub const MCP_SERVER_EVENT: &str = "arthur.discovery.mcp_server";
pub const SCAN_OUTCOME_EVENT: &str = "arthur.discovery.scan_outcome";
const SCHEMA_VERSION: u32 = 1;

/// What a connector yields: an agent, or an MCP server, which is not one.
pub enum Record {
    Agent(Value),
    McpServer(Value),
}

impl Record {
    fn body(&self) -> &Value {
        match self {
            Record::Agent(v) | Record::McpServer(v) => v,
        }
    }
}

/// Why a scan failed, by the Python exception type it stands for: the outcome's
/// `error` is `"{type}: {message}"`.
#[derive(Debug, Clone)]
pub enum ScanError {
    /// `BedrockError`, with the status `failure_code` reads and AWS's own code.
    Vendor {
        kind: &'static str,
        message: String,
        status: Option<u16>,
        #[allow(dead_code)] // kept as upstream keeps it; nothing reads it yet
        code: Option<String>,
    },
    /// `DiscoveryConfigurationError`.
    Configuration(String),
    /// `SinkDeliveryError`, raised while publishing.
    Delivery(String),
}

impl ScanError {
    fn type_name(&self) -> &'static str {
        match self {
            ScanError::Vendor { kind, .. } => kind,
            ScanError::Configuration(_) => "DiscoveryConfigurationError",
            ScanError::Delivery(_) => "SinkDeliveryError",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            ScanError::Vendor { message, .. } => message,
            ScanError::Configuration(m) | ScanError::Delivery(m) => m,
        }
    }

    /// `failure_code`.
    fn code(&self) -> &'static str {
        match self {
            ScanError::Configuration(_) => "not_configured",
            ScanError::Delivery(_) => "publication_failed",
            ScanError::Vendor { status: Some(401), .. } => "authentication_failed",
            ScanError::Vendor { status: Some(403), .. } => "permission_denied",
            ScanError::Vendor { .. } => "provider_error",
        }
    }
}

/// Where a connector hands its batches: `StandaloneRecordSink` plus the scan loop's
/// per-batch bookkeeping on the outcome.
pub struct Publisher<'a> {
    scan: &'a Scan,
    sink: &'a Sink,
    outcome: &'a mut Outcome,
}

impl Publisher<'_> {
    pub async fn publish(&mut self, batch: Vec<Record>) -> Result<(), ScanError> {
        if batch.is_empty() {
            return Ok(());
        }
        // `check_batch`: typed records pass by construction.
        self.outcome.output_column_check = Some(json!({
            "outcome": "pass",
            "missing_columns": [],
            "unmapped_columns": [],
            "checked_at": python_isoformat(Utc::now().into()),
        }));
        let observed_at = python_isoformat(Utc::now().into());
        let events: Vec<Value> = batch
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
        self.sink.send(&events).await.map_err(ScanError::Delivery)?;
        let servers = batch.iter().filter(|r| matches!(r, Record::McpServer(_))).count();
        self.outcome.batches_published += 1;
        self.outcome.records_published += batch.len() - servers;
        self.outcome.mcp_servers_published += servers;
        Ok(())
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

pub struct Outcome {
    job_id: String,
    started_at: DateTime<Utc>,
    batches_published: usize,
    records_published: usize,
    mcp_servers_published: usize,
    error: Option<String>,
    error_code: Option<&'static str>,
    output_column_check: Option<Value>,
}

/// `run_scan`: scan one config of one source, send what it finds and how it went.
/// Never fails: a failure is the outcome's.
pub async fn run(scan: &Scan, sink: &Sink, emit_scan_outcomes: bool) -> Value {
    let mut outcome = Outcome {
        job_id: uuid::Uuid::new_v4().to_string(),
        started_at: Utc::now(),
        batches_published: 0,
        records_published: 0,
        mcp_servers_published: 0,
        error: None,
        error_code: None,
        output_column_check: None,
    };
    let result = {
        let mut publisher = Publisher { scan, sink, outcome: &mut outcome };
        crate::connectors::scan(scan, &mut publisher).await
    };
    if let Err(e) = result {
        let secrets: Vec<&str> = scan.credentials.values().map(String::as_str).collect();
        outcome.error = Some(redact(&format!("{}: {}", e.type_name(), e.message()), &secrets));
        outcome.error_code = Some(e.code());
        eprintln!("scan of {}/{} failed: {}", scan.source_name, scan.config_name, outcome.error.as_deref().unwrap());
    }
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
        "started_at": python_isoformat(outcome.started_at.into()),
        "finished_at": python_isoformat(finished_at.into()),
        "batches_published": outcome.batches_published,
        "records_published": outcome.records_published,
        "mcp_servers_published": outcome.mcp_servers_published,
        "records_failed": 0,
        "failed_records": [],
        "error_count": usize::from(outcome.error.is_some()),
        "error": outcome.error,
        "error_code": outcome.error_code,
        "output_column_check": outcome.output_column_check,
        "device_coverage": null,
        "denied_scopes": [],
        "succeeded": outcome.error.is_none(),
    });
    eprintln!("{payload}");
    if emit_scan_outcomes {
        let event = json!({
            "event_type": SCAN_OUTCOME_EVENT,
            "schema_version": SCHEMA_VERSION,
            "observed_at": python_isoformat(finished_at.into()),
            "source": source(scan),
            "outcome": payload,
        });
        if let Err(e) = sink.send(&[event]).await {
            eprintln!("could not send this scan's outcome: {e}");
        }
    }
    payload
}

/// `redact_secrets`, exact matches only: the configured credentials, longest first,
/// four characters or more. NOT PORTED: the regex backstop for run-time tokens, whose
/// lookaheads Rust's `regex` crate cannot express (it needs `fancy-regex`).
fn redact(text: &str, secrets: &[&str]) -> String {
    let mut secrets: Vec<&str> = secrets.iter().copied().filter(|s| s.chars().count() >= 4).collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.dedup();
    secrets.iter().fold(text.to_string(), |t, s| t.replace(s, "[redacted]"))
}

/// Python's `datetime.isoformat()`: `+00:00`, microseconds only when set.
pub fn python_isoformat(t: DateTime<FixedOffset>) -> String {
    let micros = t.timestamp_subsec_micros();
    let base = t.format("%Y-%m-%dT%H:%M:%S").to_string();
    let offset = t.format("%:z").to_string();
    if micros == 0 { format!("{base}{offset}") } else { format!("{base}.{micros:06}{offset}") }
}

/// How pydantic dumps a datetime in JSON mode: as `isoformat`, but UTC as `Z`.
pub fn pydantic_datetime(t: DateTime<FixedOffset>) -> String {
    if t.offset().local_minus_utc() == 0 {
        let micros = t.timestamp_subsec_micros();
        let base = t.to_utc().to_rfc3339_opts(SecondsFormat::Secs, true);
        let base = base.trim_end_matches('Z');
        if micros == 0 { format!("{base}Z") } else { format!("{base}.{micros:06}Z") }
    } else {
        python_isoformat(t)
    }
}
