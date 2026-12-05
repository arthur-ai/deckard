//! Elastic Security's side of a scan (vendor `elastic_security`). Port of
//! `discovery/siem/elastic_security/{client,connector}.py`; their docstrings are the
//! spec.
//!
//! One ES|QL call (`POST /_query`), the lookback riding in its `filter` as a range on
//! `@timestamp`. The result's columns are checked against the output contract before
//! any record is built; Query DSL is refused before anything is sent. A capped or partial
//! answer is logged, never an error.

use std::{collections::BTreeMap, time::Duration};

use base64::Engine;
use serde_json::{Map, Value, json};

use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
};

use crate::siem::{
    self,
    records::{records_from_rows, require_contract_columns},
    tls::{self, Client, HttpError, Verification},
};

pub const VENDOR: &str = "elastic_security";
const URL_FIELD: &str = "elasticsearch_url";
const API_KEY_FIELD: &str = "api_key";
const CA_CERTIFICATE_FIELD: &str = "ca_certificate";
const TLS_VERIFICATION_FIELD: &str = "tls_verification";
pub const SENSITIVE_FIELDS: &[&str] = &[API_KEY_FIELD];
const BATCH_SIZE: usize = 500;
const NO_FIELDS_COLUMN: &str = "<no-fields>";
const QUERY_ERROR_TYPES: &[&str] = &["parsing_exception", "verification_exception"];

struct Settings {
    url: String,
    api_key: String,
    ca_certificate: Option<String>,
    tls_verification: Verification,
}

/// `settings_from`.
fn settings_from(credentials: &BTreeMap<String, String>, fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let config = |m: String| ScanError::Configuration(m);
    let get = |m: &BTreeMap<String, String>, k: &str| {
        deckard_core::py::strip(m.get(k).map(String::as_str).unwrap_or_default()).to_string()
    };
    let url = get(fields, URL_FIELD);
    let api_key = get(credentials, API_KEY_FIELD);
    let missing: Vec<&str> =
        [(URL_FIELD, &url), (API_KEY_FIELD, &api_key)].iter().filter(|(_, v)| v.is_empty()).map(|(k, _)| *k).collect();
    if !missing.is_empty() {
        return Err(config(format!(
            "Elastic source is missing required field(s): {}. elasticsearch_url is a source field; api_key is a secret.",
            missing.join(", ")
        )));
    }
    if !url.to_lowercase().starts_with("https://") {
        return Err(config(format!(
            "Elastic elasticsearch_url must be https, got {}. The API key travels in a request header.",
            siem::scheme_repr(&url)
        )));
    }
    if let Some(problem) = tls::address_problem(&url) {
        return Err(config(format!("Elastic elasticsearch_url {problem}. Expected https://host or https://host:port.")));
    }
    let ca_certificate = Some(get(fields, CA_CERTIFICATE_FIELD)).filter(|c| !c.is_empty());
    let tls_verification = tls::parse_verification(fields.get(TLS_VERIFICATION_FIELD), "Elastic")?;
    let api_key =
        if api_key.contains(':') { base64::engine::general_purpose::STANDARD.encode(api_key.as_bytes()) } else { api_key };
    Ok(Settings { url, api_key, ca_certificate, tls_verification })
}

/// `esql_text`.
fn esql_text(query: &str) -> Result<String, ScanError> {
    let text = deckard_core::py::strip(query);
    if text.is_empty() {
        return Err(ScanError::Configuration(
            "Elastic source config has no query. It needs ES|QL whose results carry external_id, name and last_seen.".into(),
        ));
    }
    if text.starts_with('{') {
        return Err(ScanError::Configuration(
            "Elastic source config's query is Query DSL. Elastic sources take ES|QL (Elasticsearch 8.14 or later), because only ES|QL can name its output columns -- with STATS ... BY, EVAL, RENAME and KEEP -- and the result must carry external_id, name and last_seen. Example: FROM logs-* | WHERE destination.domain == \"api.openai.com\" | STATS last_seen = MAX(@timestamp) BY external_id = host.name | EVAL name = external_id | LIMIT 10000".into(),
        ));
    }
    Ok(text.to_string())
}

/// `_instance`: host, a port other than 443, and any path.
fn instance(url: &str) -> String {
    let (host, port, path, _) = tls::split_url(url);
    let mut host = if host.is_empty() { url.to_lowercase() } else { host };
    if host.contains(':') {
        host = format!("[{host}]");
    }
    if let Some(p) = port.filter(|p| *p != 443 && *p != 0) {
        host = format!("{host}:{p}");
    }
    format!("{host}{}", path.trim_end_matches('/'))
}

fn elastic_error(message: String, status: Option<u16>) -> ScanError {
    ScanError::Vendor { kind: "ElasticError", message, status, code: None }
}

/// `_error_of`: the error's type and reason.
fn error_of(response: &tls::Response) -> (String, String) {
    let Some(Value::Object(body)) = response.json() else { return Default::default() };
    match body.get("error") {
        Some(Value::String(s)) if !s.is_empty() => (String::new(), s.clone()),
        Some(Value::Object(e)) if !e.is_empty() => {
            let s = |k: &str| e.get(k).filter(|v| !v.is_null() && v.as_str() != Some("")).map(siem::py_str).unwrap_or_default();
            (s("type"), s("reason"))
        }
        _ => Default::default(),
    }
}

fn hint(status: u16, reason: &str) -> &'static str {
    if status == 401 {
        return ". The API key was rejected: it may be expired or invalidated, or not an Elasticsearch API key (an Elastic Cloud organization key cannot query a cluster). Paste the 'encoded' value.";
    }
    if status == 403 {
        return ". The API key cannot run this query: it needs 'read' on every index it names.";
    }
    if status == 400 && reason.contains("Unknown index") {
        return ". Either no index matches that name, or the API key lacks 'read' on it -- Elasticsearch reports both the same way.";
    }
    if reason.contains("no handler found") {
        return ". This cluster may predate ES|QL, which needs Elasticsearch 8.14 or later.";
    }
    ""
}

struct EsqlResult {
    columns: Vec<String>,
    rows: Vec<Map<String, Value>>,
}

/// `ElasticClient.query`.
fn query(settings: &Settings, http: &Client, esql: &str, lookback_hours: Option<u32>) -> Result<EsqlResult, ScanError> {
    let mut body = json!({"query": esql});
    if let Some(h) = lookback_hours {
        body["filter"] = json!({"range": {"@timestamp": {"gte": format!("now-{h}h")}}});
    }
    let url = format!("{}/_query?format=json", settings.url.trim_end_matches('/'));
    let auth = format!("ApiKey {}", settings.api_key);
    let response = http
        .request(
            "POST",
            &url,
            &[("Authorization", &auth), ("Accept", "application/json")],
            Some(("application/json", body.to_string().into_bytes())),
        )
        .map_err(|e| match e {
            HttpError::Tls(text) => ScanError::Configuration(format!(
                "Elastic POST /_query: TLS verification failed ({text}). If the cluster uses a private CA -- a self-managed cluster's auto-generated http_ca.crt, for one -- set ca_certificate; if its certificate does not name the host the engine uses, set tls_verification to ca_only with that ca_certificate."
            )),
            HttpError::Connection(text) => ScanError::other(
                "ConnectionError",
                format!(
                    "Elastic POST /_query unreachable: {text}. A self-managed cluster needs an engine inside its network; an Elastic Cloud deployment behind traffic filters needs the engine's address allowed."
                ),
            ),
        })?;
    if response.status != 200 {
        let (kind, reason) = error_of(&response);
        let suffix = if reason.is_empty() {
            String::new()
        } else if kind.is_empty() {
            format!(": {reason}")
        } else {
            format!(": {kind}: {reason}")
        };
        let detail = format!("{suffix}{}", hint(response.status, &reason));
        if response.status == 400 && QUERY_ERROR_TYPES.contains(&kind.as_str()) {
            return Err(ScanError::Configuration(format!(
                "Elasticsearch rejected the source config's ES|QL (status 400){detail}. Correct the query."
            )));
        }
        return Err(elastic_error(
            format!("Elastic POST /_query failed with HTTP {}{detail}", response.status),
            Some(response.status),
        ));
    }
    let payload = response.json();
    let Some(Value::Object(payload)) = payload.filter(|p| p.get("columns").is_some_and(Value::is_array)) else {
        return Err(elastic_error(
            format!(
                "Elastic POST /_query answered HTTP {} with a body that is not an ES|QL result ({}). Check that elasticsearch_url is the Elasticsearch endpoint itself, not Kibana or a proxy's login page.",
                response.status,
                response.header("Content-Type").filter(|c| !c.is_empty()).unwrap_or_else(|| "no content type".into())
            ),
            Some(response.status),
        ));
    };
    let columns: Vec<Option<String>> = payload["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string))
        .collect();
    let values = match payload.get("values") {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(Value::Array(v)) => Some(v.clone()),
        Some(Value::Bool(false)) => Some(Vec::new()),
        Some(Value::String(s)) if s.is_empty() => Some(Vec::new()),
        Some(Value::Object(o)) if o.is_empty() => Some(Vec::new()),
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => Some(Vec::new()),
        Some(_) => None,
    };
    let well_formed = columns.iter().all(Option::is_some)
        && values.as_ref().is_some_and(|v| v.iter().all(|r| r.as_array().is_some_and(|r| r.len() == columns.len())));
    if !well_formed {
        return Err(elastic_error(
            format!(
                "Elastic POST /_query answered HTTP {} with a malformed ES|QL result: every column needs a name and every row one value per column.",
                response.status
            ),
            Some(response.status),
        ));
    }
    let names: Vec<String> = columns.into_iter().map(Option::unwrap).collect();
    let rows = values
        .unwrap()
        .iter()
        .map(|r| names.iter().cloned().zip(r.as_array().unwrap().iter().cloned()).collect())
        .collect();
    Ok(EsqlResult { columns: names, rows })
}

/// Run one (source, config) of vendor `elastic_security` to its outcome. Blocking.
pub fn run_scan(
    scan: &Scan,
    sink: &mut dyn Sink,
    emit_scan_outcomes: bool,
    should_stop: Option<deckard_core::registry::StopCheck<'_>>,
) -> Value {
    let mut publisher = run::start(scan, sink);
    if let Some(stop) = should_stop {
        publisher.stop_when(stop);
    }
    let result = self::scan(&mut publisher);
    run::finish(publisher, result, emit_scan_outcomes)
}

fn scan(publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let settings = settings_from(&scan.credentials, &scan.source_fields)?;
    let esql = esql_text(&scan.query)?;
    let instance = instance(&settings.url);
    let subject = format!("Source config '{}' ({VENDOR})", scan.config_name);
    let http = Client::new(
        settings.ca_certificate.as_deref(),
        settings.tls_verification,
        "Elastic",
        Duration::from_secs(10),
        Duration::from_secs(90),
    )?;
    log::info!(
        "Elastic scan starting against {instance}, lookback {}",
        if scan.lookback_hours > 0 { format!("{}h", scan.lookback_hours) } else { "all time".into() }
    );
    if publisher.should_stop() {
        return Ok(());
    }
    let result = query(&settings, &http, &esql, (scan.lookback_hours > 0).then_some(scan.lookback_hours as u32))?;
    if result.rows.is_empty() && result.columns.iter().any(|c| c == NO_FIELDS_COLUMN) {
        log::warn!("Elastic query matched no index, so there is nothing to read.");
        return Ok(());
    }
    if let Err((error, check)) = require_contract_columns(&result.columns, &subject) {
        publisher.set_output_column_check(check);
        return Err(error);
    }
    let records = records_from_rows(&result.rows, VENDOR, &instance, &esql, None);
    log::info!("Elastic query returned {} row(s), {} record(s)", result.rows.len(), records.len());
    let mut records = records.into_iter();
    loop {
        let batch: Vec<Record> = records.by_ref().take(BATCH_SIZE).collect();
        if batch.is_empty() {
            return Ok(());
        }
        publisher.publish(batch)?;
    }
}
