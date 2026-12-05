//! Splunk Enterprise's side of a scan (vendor `splunk_enterprise`). Port of
//! `discovery/siem/splunk/{client,connector}.py`; their docstrings are the spec.
//!
//! A search is a job: created (`POST /services/search/v2/jobs`), polled until done,
//! read a page at a time, and deleted whatever happened. The source config's SPL names
//! the output columns; the first page's are checked against the output contract before
//! any record is built. GETs and DELETEs are retried on 429/5xx and dropped connections;
//! the POST that creates the search is not, as a retry could start a second search.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use serde_json::{Map, Value};

use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, ScanError},
};

use crate::{
    google_http::encode,
    siem::{
        self, py_str,
        records::{records_from_rows, require_contract_columns},
        tls::{self, Client, HttpError, Verification},
    },
};

pub const VENDOR: &str = "splunk_enterprise";
const BASE_URL_FIELD: &str = "base_url";
const AUTH_TOKEN_FIELD: &str = "auth_token";
const CA_CERTIFICATE_FIELD: &str = "ca_certificate";
const TLS_VERIFICATION_FIELD: &str = "tls_verification";
pub const SENSITIVE_FIELDS: &[&str] = &[AUTH_TOKEN_FIELD];
const QUEUED_LIMIT: Duration = Duration::from_secs(600);
const PAGE_SIZE: usize = 10_000;
const JOBS: &str = "/services/search/v2/jobs";
const MAX_ATTEMPTS: u32 = 5;

struct Settings {
    base_url: String,
    auth_token: String,
    ca_certificate: Option<String>,
    tls_verification: Verification,
}

/// `settings_from`.
fn settings_from(credentials: &BTreeMap<String, String>, fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let config = |m: String| ScanError::Configuration(m);
    let base_url = deckard_core::py::strip(fields.get(BASE_URL_FIELD).map(String::as_str).unwrap_or_default()).to_string();
    let mut missing: Vec<&str> =
        SENSITIVE_FIELDS.iter().copied().filter(|k| credentials.get(*k).is_none_or(|v| v.is_empty())).collect();
    if base_url.is_empty() {
        missing.insert(0, BASE_URL_FIELD);
    }
    if !missing.is_empty() {
        return Err(config(format!(
            "Splunk source is missing required field(s): {}. base_url is a source field; auth_token is a secret.",
            missing.join(", ")
        )));
    }
    if !base_url.to_lowercase().starts_with("https://") {
        return Err(config(format!(
            "Splunk base_url must be https, got {}. The token travels in a request header.",
            siem::scheme_repr(&base_url)
        )));
    }
    if let Some(problem) = tls::address_problem(&base_url) {
        return Err(config(format!("Splunk base_url {problem}. It must be just https://host:port.")));
    }
    let (_, _, path, query) = tls::split_url(&base_url);
    if !path.trim_matches('/').is_empty() || !query.is_empty() {
        return Err(config(format!(
            "Splunk base_url must be just https://host:port, got {} with a path or a query string.",
            instance(&base_url)
        )));
    }
    let tls_verification = tls::parse_verification(fields.get(TLS_VERIFICATION_FIELD), "Splunk")?;
    Ok(Settings {
        base_url,
        auth_token: credentials[AUTH_TOKEN_FIELD].clone(),
        ca_certificate: fields
            .get(CA_CERTIFICATE_FIELD)
            .map(|c| deckard_core::py::strip(c).to_string())
            .filter(|c| !c.is_empty()),
        tls_verification,
    })
}

/// `_instance`: host, and the port when the URL names one.
fn instance(base_url: &str) -> String {
    let (host, port, _, _) = tls::split_url(base_url);
    let host = if host.is_empty() { base_url.to_string() } else { host };
    match port {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// `search_text`.
fn search_text(query: &str) -> Result<String, ScanError> {
    let text = deckard_core::py::strip(query);
    if text.is_empty() {
        return Err(ScanError::Configuration(
            "Splunk source config has no query. It needs SPL whose results carry external_id, name and last_seen.".into(),
        ));
    }
    let first = text.split(deckard_core::py::is_space).next().unwrap_or_default().to_lowercase();
    if first == "search" || text.starts_with('|') { Ok(text.to_string()) } else { Ok(format!("search {text}")) }
}

/// `quote(sid, safe='')`.
fn quote(s: &str) -> String {
    encode(s).replace('+', "%20")
}

fn splunk_error(message: String, status: Option<u16>) -> ScanError {
    ScanError::Vendor { kind: "SplunkError", message, status, code: None }
}

/// `_job_messages`.
fn job_messages(raw: Option<&Value>) -> Vec<String> {
    match raw {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_object)
            .filter(|m| m.get("text").is_some_and(truthy))
            .map(|m| match m.get("type").filter(|t| truthy(t)) {
                Some(t) => format!("{}: {}", py_str(t), py_str(&m["text"])),
                None => py_str(&m["text"]),
            })
            .collect(),
        Some(Value::Object(map)) => map
            .iter()
            .flat_map(|(kind, texts)| match texts {
                Value::Array(t) => t.iter().map(|t| format!("{kind}: {}", py_str(t))).collect::<Vec<_>>(),
                other => vec![format!("{kind}: {}", py_str(other))],
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `_flag`.
fn flag(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => matches!(deckard_core::py::strip(s).to_lowercase().as_str(), "1" | "true"),
        Some(v) => truthy(v),
        None => false,
    }
}

fn hint(status: u16, path: &str) -> &'static str {
    match status {
        401 => {
            ". The token was refused: wrong or expired, issued by another instance, an HTTP Event Collector token (which cannot search), or the search head's KV Store is down, which disables token authentication"
        }
        403 => ". The token's role lacks a capability this search needs",
        404 if path == JOBS => ". The v2 search API needs Splunk 9.0.1 or later",
        _ => "",
    }
}

/// `_messages_suffix`.
fn messages_suffix(body: &[u8]) -> String {
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(body) else { return String::new() };
    let joined = job_messages(map.get("messages")).join("; ");
    if joined.is_empty() { String::new() } else { format!(": {}", joined.chars().take(500).collect::<String>()) }
}

struct JobStatus {
    dispatch_state: String,
    is_done: bool,
    is_failed: bool,
    result_count: usize,
    messages: Vec<String>,
}

struct Splunk {
    http: Client,
    base_url: String,
    token: String,
}

/// Why a call failed: Splunk's error, or the transport's, which the caller may retry.
enum CallError {
    Scan(ScanError),
    Transport(HttpError),
}

impl Splunk {
    fn url(&self, path: &str, params: &[(&str, String)]) -> String {
        let mut query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect();
        query.push("output_mode=json".into());
        format!("{}{path}?{}", self.base_url.trim_end_matches('/'), query.join("&"))
    }

    fn send(&self, method: &str, path: &str, params: &[(&str, String)], form: Option<&[(&str, String)]>) -> Result<tls::Response, CallError> {
        let auth = format!("Bearer {}", self.token);
        let body = form.map(|f| {
            let encoded: Vec<String> = f.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect();
            ("application/x-www-form-urlencoded", encoded.join("&").into_bytes())
        });
        self.http
            .request(method, &self.url(path, params), &[("Authorization", &auth), ("Accept", "application/json")], body)
            .map_err(|e| match e {
                HttpError::Tls(text) => CallError::Scan(splunk_error(
                    format!(
                        "Splunk {method} {path}: TLS verification failed ({text}). If the search head uses a private CA, set ca_certificate; if it still has Splunk's default certificate, which names no host, set tls_verification to ca_only."
                    ),
                    None,
                )),
                other => CallError::Transport(other),
            })
    }

    /// `_call`.
    fn call(
        &self,
        method: &str,
        path: &str,
        ok: &[u16],
        params: &[(&str, String)],
        form: Option<&[(&str, String)]>,
    ) -> Result<Map<String, Value>, ScanError> {
        let attempts = if matches!(method, "GET" | "DELETE") { MAX_ATTEMPTS } else { 1 };
        for attempt in 1..=attempts {
            let response = match self.send(method, path, params, form) {
                Ok(r) => r,
                Err(CallError::Scan(e)) => return Err(e),
                Err(CallError::Transport(HttpError::Connection(text) | HttpError::Tls(text))) => {
                    if attempt == attempts {
                        return Err(ScanError::other(
                            "ConnectionError",
                            format!(
                                "Splunk {method} {path} unreachable: {text}. An on-premises search head needs an engine inside its network; Splunk Cloud needs the engine's address on its search-api IP allow list."
                            ),
                        ));
                    }
                    std::thread::sleep(siem::backoff(attempt, None));
                    continue;
                }
            };
            if ok.contains(&response.status) {
                return object_body(&response, method, path);
            }
            if siem::RETRY_STATUSES.contains(&response.status) && attempt < attempts {
                std::thread::sleep(siem::backoff(attempt, response.header("Retry-After").as_deref()));
                continue;
            }
            let messages = messages_suffix(&response.body);
            return Err(ScanError::Vendor {
                kind: "SplunkError",
                message: format!(
                    "Splunk {method} {path} failed with HTTP {}{}{messages}",
                    response.status,
                    hint(response.status, path)
                ),
                status: Some(response.status),
                code: Some(messages),
            });
        }
        unreachable!("the last attempt returns")
    }

    fn create_job(&self, search: &str, earliest: Option<String>) -> Result<String, ScanError> {
        let mut form = vec![("search", search.to_string()), ("exec_mode", "normal".into()), ("latest_time", "now".into())];
        if let Some(e) = earliest {
            form.push(("earliest_time", e));
        }
        let body = match self.call("POST", JOBS, &[200, 201], &[], Some(&form)) {
            Ok(b) => b,
            Err(ScanError::Vendor { status: Some(400), code, .. }) => {
                return Err(ScanError::Configuration(format!(
                    "Splunk refused the source config's query (status 400){}",
                    code.unwrap_or_default()
                )));
            }
            Err(e) => return Err(e),
        };
        match body.get("sid").filter(|s| truthy(s)) {
            Some(sid) => Ok(py_str(sid)),
            None => Err(splunk_error("Splunk accepted the search but returned no sid".into(), None)),
        }
    }

    fn job_status(&self, sid: &str) -> Result<JobStatus, ScanError> {
        let body = self.call("GET", &format!("{JOBS}/{}", quote(sid)), &[200], &[], None)?;
        let entry = body.get("entry").and_then(Value::as_array).and_then(|e| e.first());
        let Some(entry) = entry else {
            return Err(splunk_error(format!("Splunk returned no status for search {sid}"), None));
        };
        let content = entry.get("content").and_then(Value::as_object).cloned().unwrap_or_default();
        let result_count = match content.get("resultCount") {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) as usize,
            Some(Value::String(s)) if !s.is_empty() => deckard_core::py::int(s).unwrap_or(0).max(0) as usize,
            _ => 0,
        };
        Ok(JobStatus {
            dispatch_state: content.get("dispatchState").filter(|v| truthy(v)).map(py_str).unwrap_or_default(),
            is_done: flag(content.get("isDone")),
            is_failed: flag(content.get("isFailed")),
            result_count,
            messages: job_messages(content.get("messages")),
        })
    }

    fn results(&self, sid: &str, offset: usize) -> Result<(Vec<String>, Vec<Map<String, Value>>), ScanError> {
        let body = self.call(
            "GET",
            &format!("{JOBS}/{}/results", quote(sid)),
            &[200],
            &[("offset", offset.to_string()), ("count", PAGE_SIZE.to_string())],
            None,
        )?;
        let columns = body
            .get("fields")
            .and_then(Value::as_array)
            .map(|f| {
                f.iter()
                    .map(|f| match f {
                        Value::Object(o) => o.get("name").map(py_str).unwrap_or_else(|| "None".into()),
                        other => py_str(other),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rows = body
            .get("results")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_object).cloned().collect())
            .unwrap_or_default();
        Ok((columns, rows))
    }

    fn delete_job(&self, sid: &str) {
        if let Err(e) = self.call("DELETE", &format!("{JOBS}/{}", quote(sid)), &[200, 204], &[], None) {
            log::warn!("Splunk search {sid} could not be deleted and holds a search slot until it expires: {}", e.message());
        }
    }
}

/// `_object_body`.
fn object_body(response: &tls::Response, method: &str, path: &str) -> Result<Map<String, Value>, ScanError> {
    if response.body.is_empty() {
        return Ok(Map::new());
    }
    match response.json() {
        Some(Value::Object(map)) => Ok(map),
        Some(other) => Err(splunk_error(
            format!(
                "Splunk {method} {path} returned HTTP {} with a JSON {} where an object was expected.",
                response.status,
                match other {
                    Value::Array(_) => "list",
                    Value::String(_) => "str",
                    Value::Bool(_) => "bool",
                    Value::Null => "NoneType",
                    Value::Number(n) if n.is_f64() => "float",
                    _ => "int",
                }
            ),
            Some(response.status),
        )),
        None => Err(splunk_error(
            format!(
                "Splunk {method} {path} returned HTTP {} with a body that is not JSON. Something in front of the search head, such as a proxy or load balancer, may have answered instead of splunkd.",
                response.status
            ),
            Some(response.status),
        )),
    }
}

/// Run one (source, config) of vendor `splunk_enterprise` to its outcome. Blocking.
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
    let query = search_text(&scan.query)?;
    let instance = instance(&settings.base_url);
    let subject = format!("Source config '{}' ({VENDOR})", scan.config_name);
    let http = Client::new(
        settings.ca_certificate.as_deref(),
        settings.tls_verification,
        "Splunk",
        Duration::from_secs(30),
        Duration::from_secs(30),
    )?;
    let splunk = Splunk { http, base_url: settings.base_url.clone(), token: settings.auth_token.clone() };
    let earliest = (scan.lookback_hours > 0).then(|| format!("-{}h", scan.lookback_hours));
    log::info!(
        "Splunk scan starting against {instance}, lookback {}",
        earliest.as_ref().map(|_| format!("{}h", scan.lookback_hours)).unwrap_or_else(|| "all time".into())
    );
    let sid = splunk.create_job(&query, earliest)?;
    let result = read_job(&splunk, publisher, &sid, &instance, &query, &subject);
    splunk.delete_job(&sid);
    result
}

/// `wait_for_job` and the results loop, between creating the job and deleting it.
fn read_job(
    splunk: &Splunk,
    publisher: &mut Publisher<'_>,
    sid: &str,
    instance: &str,
    query: &str,
    subject: &str,
) -> Result<(), ScanError> {
    let mut delay = 0.5f64;
    let mut queued_since: Option<Instant> = None;
    let status = loop {
        let status = splunk.job_status(sid)?;
        if status.is_failed || status.dispatch_state == "FAILED" {
            let detail =
                if status.messages.is_empty() { String::new() } else { format!(": {}", status.messages.join("; ")) };
            return Err(ScanError::Configuration(format!("Splunk search {sid} failed{detail}")));
        }
        if status.is_done {
            break status;
        }
        if status.dispatch_state == "QUEUED" {
            let since = *queued_since.get_or_insert_with(Instant::now);
            if since.elapsed() > QUEUED_LIMIT {
                return Err(splunk_error(
                    format!(
                        "Splunk search {sid} stayed queued for over {}s. The token's user is likely at its concurrent search quota (srchJobsQuota), or the search head at its search limit.",
                        QUEUED_LIMIT.as_secs()
                    ),
                    None,
                ));
            }
        } else {
            queued_since = None;
        }
        if publisher.should_stop() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs_f64(delay));
        delay = (delay * 2.0).min(5.0);
    };
    let (mut read, mut published) = (0usize, 0usize);
    loop {
        let (columns, rows) = splunk.results(sid, read)?;
        if rows.is_empty() {
            break;
        }
        if read == 0
            && let Err((error, check)) = require_contract_columns(&columns, subject)
        {
            publisher.set_output_column_check(check);
            return Err(error);
        }
        read += rows.len();
        let records = records_from_rows(&rows, VENDOR, instance, query, None);
        published += records.len();
        publisher.publish(records)?;
        if read >= status.result_count || publisher.should_stop() {
            break;
        }
    }
    log::info!("Splunk scan read {read} of {} result row(s), {published} record(s)", status.result_count);
    Ok(())
}
