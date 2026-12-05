//! GCP Vertex AI Agent Engine's side of a scan. Port of
//! `discovery/cloud/gcp_vertex/connector.py` and `audit.py`; their module docstrings are
//! the spec.
//!
//! Lists the Agent Engines (Google's API still calls them reasoning engines) in one
//! project and region, one record per engine, the resource name copied verbatim as both
//! `external_id` and its one service name. With `read_audit_logs`, also reads the
//! project's Data Access audit log for the service accounts that call Vertex models
//! directly, one record per (service account, region); a refused read is logged and
//! leaves the listing's records as they are.
//!
//! WHAT GOOGLE ANSWERED. A refused call is google-genai's `ClientError`/`ServerError`,
//! carrying its HTTP status (so 401 and 403 are told apart) and reported in its words:
//! `{code} {status}. {the response body as a Python dict}`. A refused credential is
//! google-auth's `RefreshError`, 401.
//!
//! DIFFERENCES. The listing is the REST call `agentplatform`'s `runtimes.list()` makes
//! (`GET .../v1beta1/projects/P/locations/L/reasoningEngines`, paged by `pageToken`),
//! made directly. A stop asked for (scan_timeout, shutdown) is honoured between pages.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, FixedOffset, Utc};
use regex::Regex;
use serde_json::{Value, json};

use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::{isoformat_utc, pydantic_datetime},
};

use crate::gcp_credentials::{self, Credentials, Token};
use crate::google_http::{self, Http, PyJson};

pub const VENDOR: &str = "gcp_vertex";
pub const SENSITIVE_FIELDS: &[&str] = &[gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD];
const PROJECT_ID_FIELD: &str = "project_id";
const LOCATION_FIELD: &str = "location";
const READ_AUDIT_LOGS_FIELD: &str = "read_audit_logs";
const DEFAULT_LOCATION: &str = "us-central1";
pub const ALLOW_ADC_ENV_VAR: &str = "ARTHUR_ENGINE_GCP_VERTEX_ALLOW_ADC";
const BATCH_SIZE: usize = 100;
const API_VERSION: &str = "v1beta1";

struct Settings {
    project_id: String,
    location: String,
    read_audit_logs: bool,
}

/// `settings_from`.
fn settings_from(fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let get = |k: &str| fields.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let project_id = get(PROJECT_ID_FIELD);
    if project_id.is_empty() {
        return Err(ScanError::other(
            "ValueError",
            format!("Vertex AI source is missing required field '{PROJECT_ID_FIELD}'. It is a source field, not a secret."),
        ));
    }
    let location = Some(get(LOCATION_FIELD)).filter(|l| !l.is_empty()).unwrap_or_else(|| DEFAULT_LOCATION.into());
    let read_audit_logs = ["true", "1", "yes"].contains(&get(READ_AUDIT_LOGS_FIELD).to_lowercase().as_str());
    Ok(Settings { project_id, location, read_audit_logs })
}

/// Run one (source, config) of vendor `gcp_vertex` to its outcome. Blocking.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool, should_stop: Option<deckard_core::registry::StopCheck<'_>>) -> Value {
    let mut publisher = run::start(scan, sink);
    if let Some(stop) = should_stop {
        publisher.stop_when(stop);
    }
    let result = self::scan(&mut publisher, Utc::now());
    run::finish(publisher, result, emit_scan_outcomes)
}

/// The base URL genai builds for a location.
fn api_base(location: &str) -> String {
    if location == "global" {
        "https://aiplatform.googleapis.com".into()
    } else {
        format!("https://{location}-aiplatform.googleapis.com")
    }
}

/// `VertexAgentEngineConnector.scan`, publishing as it goes.
fn scan(publisher: &mut Publisher<'_>, now: DateTime<Utc>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let settings = settings_from(&scan.source_fields)?;
    let configured = gcp_credentials::service_account_credentials(&scan.credentials, "Vertex AI source", ALLOW_ADC_ENV_VAR)?;
    log::info!(
        "Vertex AI Agent Engine scan starting against project {}, location {}, using {}",
        settings.project_id,
        settings.location,
        if configured.is_some() { "the source's service account key" } else { "Application Default Credentials" }
    );
    let http = Http::new();
    // `with_vendor_status`: ADC is resolved and the token minted inside the listing.
    let credentials = match configured {
        Some(c) => c,
        None => gcp_credentials::application_default(&http)?,
    };
    let token = credentials.token(&http)?;

    let mut batch: Vec<Record> = Vec::new();
    let (mut listed, mut skipped) = (0usize, 0usize);
    let base = format!(
        "{}/{API_VERSION}/projects/{}/locations/{}/reasoningEngines",
        api_base(&settings.location),
        settings.project_id,
        settings.location
    );
    let mut page_token: Option<String> = None;
    loop {
        if publisher.should_stop() {
            return Ok(());
        }
        let url = match &page_token {
            None => base.clone(),
            Some(t) => format!("{base}?pageToken={}", google_http::encode(t)),
        };
        let page = api_get(&http, &url, &token)?;
        for engine in page.get("reasoningEngines").and_then(Value::as_array).into_iter().flatten() {
            listed += 1;
            match record_for(engine, &settings) {
                None => skipped += 1,
                Some(record) => {
                    batch.push(record);
                    if batch.len() >= BATCH_SIZE {
                        publisher.publish(std::mem::take(&mut batch))?;
                    }
                }
            }
        }
        match page.get("nextPageToken").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            Some(t) => page_token = Some(t.to_string()),
            None => break,
        }
    }
    log::info!(
        "Vertex AI Agent Engine scan listed {listed} engine(s) in {}/{}, {skipped} skipped",
        settings.project_id,
        settings.location
    );
    // Unlike the listing, the audit log is a log: the lookback applies.
    if settings.read_audit_logs && !publisher.should_stop() {
        batch.extend(audit::records(&http, &credentials, &token, &settings.project_id, scan.lookback_hours, now));
    }
    for chunk in batch.chunks(BATCH_SIZE) {
        publisher.publish(chunk.to_vec())?;
    }
    Ok(())
}

/// One call to the Vertex API: its JSON, or genai's `APIError` with the status set.
fn api_get(http: &Http, url: &str, token: &Token) -> Result<Value, ScanError> {
    let auth = format!("Bearer {}", token.access_token);
    let mut headers = vec![("Authorization", auth.as_str())];
    if let Some(project) = &token.quota_project {
        headers.push(("x-goog-user-project", project.as_str()));
    }
    let response = http.get(url, &headers).map_err(|e| ScanError::other("ConnectError", e))?;
    if response.status == 200 {
        return serde_json::from_str(&response.body).map_err(|e| ScanError::other("JSONDecodeError", e.to_string()));
    }
    Err(api_error(response.status, &response.reason, &response.body))
}

/// `APIError.raise_for_response`: `{code} {status}. {details}`.
fn api_error(code: u16, reason: &str, body: &str) -> ScanError {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let (details, status) = match (&parsed, PyJson::repr(body)) {
        (Some(json @ Value::Object(_)), Some(repr)) => {
            let status = json
                .get("status")
                .or_else(|| json.get("error").and_then(|e| e.get("status")))
                .map(google_http::py_str)
                .unwrap_or_else(|| "None".into());
            (repr, status)
        }
        // Not JSON: genai makes a dict of the text and the reason phrase.
        _ => (
            format!("{{'message': {}, 'status': {}}}", deckard_core::py::repr(body), deckard_core::py::repr(reason)),
            reason.to_string(),
        ),
    };
    let kind = match code {
        400..=499 => "ClientError",
        500..=599 => "ServerError",
        _ => "APIError",
    };
    ScanError::Vendor { kind, message: format!("{code} {status}. {details}"), status: Some(code), code: None }
}

/// `parse_resource_name`: (project, location, engine id).
fn parse_resource_name(name: &str) -> Option<(&str, &str, &str)> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() != 6
        || parts[0] != "projects"
        || parts[2] != "locations"
        || parts[4] != "reasoningEngines"
        || [parts[1], parts[3], parts[5]].iter().any(|p| p.trim().is_empty())
    {
        return None;
    }
    Some((parts[1], parts[3], parts[5]))
}

/// A timestamp as pydantic reads Google's: RFC 3339, at most microseconds kept.
fn timestamp(raw: Option<&str>) -> Option<DateTime<FixedOffset>> {
    let raw = raw?.replace('Z', "+00:00");
    let raw = Regex::new(r"(\.\d{6})\d+").unwrap().replace(&raw, "$1");
    DateTime::parse_from_rfc3339(&raw).ok()
}

/// `record_for`: one engine's record, or None when it can't be addressed or dated.
fn record_for(engine: &Value, settings: &Settings) -> Option<Record> {
    let name = engine.get("name").and_then(Value::as_str).unwrap_or_default();
    let Some((_, region, engine_id)) = parse_resource_name(name) else {
        log::warn!(
            "Vertex AI returned an Agent Engine with an unrecognised resource name {}; skipped, because the name is \
             the identity every existing task is mapped by",
            deckard_core::py::repr(name)
        );
        return None;
    };
    let text = |k: &str| engine.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let Some(last_seen) = timestamp(text("updateTime")).or_else(|| timestamp(text("createTime"))) else {
        log::warn!(
            "{name}: Vertex AI reported neither an update nor a create time; skipped, because last_seen is required \
             and inventing one would date the record to the scan"
        );
        return None;
    };
    Some(Record::Agent(json!({
        "external_id": name,
        "name": text("displayName").unwrap_or(engine_id),
        "last_seen": pydantic_datetime(last_seen),
        "runs_on": "gcp",
        "creation_source": {
            "vendor": VENDOR,
            "address": {"instance": settings.project_id, "scope": region, "resource_id": engine_id},
            "observations": {"occurrences": [], "permissions": [], "service_names": [name]},
            "type": "CLOUD",
        },
    })))
}

/// `discovery/cloud/gcp_vertex/audit.py`: who calls Vertex AI models in a project.
/// `callers` (`read_entries` and `fold`) is gcp_containers' too.
pub mod audit {
    use super::*;

    const ENTRIES_LIST_URL: &str = "https://logging.googleapis.com/v2/entries:list";
    const MODEL_CALL_METHODS: &[&str] =
        &["GenerateContent", "StreamGenerateContent", "Predict", "RawPredict", "StreamRawPredict", "DirectPredict", "ServerStreamingPredict"];
    const DEFAULT_LOOKBACK_DAYS: i64 = 30;
    const MAX_ENTRIES: usize = 50_000;
    const PAGE_SIZE: usize = 1000;
    const RESOURCE_KIND: &str = "service_account";

    /// `audit_filter`.
    pub fn filter(project_id: &str, since: DateTime<Utc>) -> String {
        let methods: Vec<String> = MODEL_CALL_METHODS.iter().map(|m| format!("\"PredictionService.{m}\"")).collect();
        format!(
            "logName=\"projects/{project_id}/logs/cloudaudit.googleapis.com%2Fdata_access\" AND \
             protoPayload.serviceName=\"aiplatform.googleapis.com\" AND protoPayload.methodName:({}) AND \
             timestamp>=\"{}\"",
            methods.join(" OR "),
            isoformat_utc(since)
        )
    }

    /// `since_for`.
    pub fn since(lookback_hours: i64, now: DateTime<Utc>) -> DateTime<Utc> {
        if lookback_hours > 0 { now - Duration::hours(lookback_hours) } else { now - Duration::days(DEFAULT_LOOKBACK_DAYS) }
    }

    /// `AuditReadError` (a status), or what else stopped the read (`kind`).
    pub struct ReadError {
        pub status: Option<u16>,
        pub kind: &'static str,
        /// `Cloud Logging answered {status}: {message}`, when there is a status.
        pub message: String,
    }

    /// `read_entries`, paged.
    fn read(http: &Http, token: &Token, project_id: &str, filter: &str, mut each: impl FnMut(&Value) -> bool) -> Result<(), ReadError> {
        let auth = format!("Bearer {}", token.access_token);
        let mut headers = vec![("Authorization", auth.as_str())];
        if let Some(project) = &token.quota_project {
            headers.push(("x-goog-user-project", project.as_str()));
        }
        let mut body = json!({
            "resourceNames": [format!("projects/{project_id}")],
            "filter": filter,
            "orderBy": "timestamp desc",
            "pageSize": PAGE_SIZE,
        });
        let mut seen = BTreeSet::new();
        loop {
            let response = http
                .post(ENTRIES_LIST_URL, "application/json", &body.to_string(), &headers)
                .map_err(|_| ReadError { status: None, kind: "ConnectionError", message: String::new() })?;
            if response.status >= 400 {
                // `_error_message`: Google's own, else the reason phrase.
                let message = serde_json::from_str::<Value>(&response.body)
                    .ok()
                    .and_then(|b| b.get("error").and_then(|e| e.get("message")).filter(|m| deckard_classify::document::truthy(m)).map(google_http::py_str))
                    .unwrap_or_else(|| response.reason.clone());
                return Err(ReadError {
                    status: Some(response.status),
                    kind: "AuditReadError",
                    message: format!("Cloud Logging answered {}: {message}", response.status),
                });
            }
            let page: Value = serde_json::from_str(&response.body)
                .map_err(|_| ReadError { status: None, kind: "JSONDecodeError", message: String::new() })?;
            for entry in page.get("entries").and_then(Value::as_array).into_iter().flatten() {
                if !each(entry) {
                    return Ok(());
                }
            }
            let Some(next) = page.get("nextPageToken").and_then(Value::as_str).filter(|t| !t.is_empty()) else { return Ok(()) };
            if !seen.insert(next.to_string()) {
                return Err(ReadError {
                    status: Some(200),
                    kind: "AuditReadError",
                    message: "Cloud Logging answered 200: Cloud Logging repeated a page token".into(),
                });
            }
            body["pageToken"] = json!(next);
        }
    }

    pub struct Caller {
        pub email: String,
        pub location: String,
        pub models: BTreeSet<String>,
        pub last_seen: Option<DateTime<FixedOffset>>,
    }

    #[derive(Default)]
    pub struct Counts {
        pub read: usize,
        pub calls: usize,
        pub agent_engine_calls: usize,
        pub user_calls: usize,
        pub unparsed: usize,
        pub capped: bool,
    }

    /// `read_entries` folded (`fold`): each (service account, region) that called a
    /// model, in the order first seen.
    pub fn callers(http: &Http, token: &Token, project_id: &str, filter: &str) -> Result<(Vec<Caller>, Counts), ReadError> {
        let agent_engine = Regex::new(r"^service-\d+@gcp-sa-aiplatform-re\.iam\.gserviceaccount\.com$").unwrap();
        let service_account = Regex::new(r"^[^@\s]+@[^@\s]+\.gserviceaccount\.com$").unwrap();
        let model_path =
            Regex::new(r"^projects/[^/]+/locations/(?P<location>[^/]+)/(?:publishers/[^/]+/models|endpoints)/(?P<model>[^/:]+)").unwrap();
        let mut counts = Counts::default();
        // Keyed in the order first seen, as the Python dict is.
        let mut callers: Vec<Caller> = Vec::new();
        let result = read(http, token, project_id, filter, |entry| {
            if counts.read >= MAX_ENTRIES {
                counts.capped = true;
                return false;
            }
            counts.read += 1;
            let payload = entry.get("protoPayload").cloned().unwrap_or(Value::Null);
            let email = payload
                .get("authenticationInfo")
                .and_then(|a| a.get("principalEmail"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            let resource = payload.get("resourceName").and_then(Value::as_str).unwrap_or_default();
            let when = timestamp(entry.get("timestamp").and_then(Value::as_str).filter(|t| !t.is_empty()));
            let (Some(model), Some(when)) = (model_path.captures(resource), when) else {
                counts.unparsed += 1;
                return true;
            };
            if email.is_empty() {
                counts.unparsed += 1;
                return true;
            }
            if agent_engine.is_match(&email) {
                counts.agent_engine_calls += 1;
                return true;
            }
            if !service_account.is_match(&email) {
                counts.user_calls += 1;
                return true;
            }
            counts.calls += 1;
            let location = model["location"].to_string();
            let index = match callers.iter().position(|c| c.email == email && c.location == location) {
                Some(i) => i,
                None => {
                    callers.push(Caller { email: email.clone(), location, models: BTreeSet::new(), last_seen: None });
                    callers.len() - 1
                }
            };
            let caller = &mut callers[index];
            caller.models.insert(model["model"].to_string());
            if caller.last_seen.is_none_or(|seen| when > seen) {
                caller.last_seen = Some(when);
            }
            true
        });
        result.map(|()| (callers, counts))
    }

    /// `audit_records`: the project's model callers as records; a refused read is logged.
    pub fn records(http: &Http, _credentials: &Credentials, token: &Token, project_id: &str, lookback_hours: i64, now: DateTime<Utc>) -> Vec<Record> {
        let filter = filter(project_id, since(lookback_hours, now));
        let (callers, counts) = match callers(http, token, project_id, &filter) {
            Err(ReadError { status: Some(status), .. }) => {
                log::warn!(
                    "Vertex AI audit log not read for project {project_id} (HTTP {status}). Reading Data Access audit \
                     logs needs roles/logging.privateLogViewer on the project; the Agent Engine listing is unaffected."
                );
                return Vec::new();
            }
            Err(ReadError { kind, .. }) => {
                log::warn!("Vertex AI audit log not read for project {project_id} ({kind}); the Agent Engine listing is unaffected.");
                return Vec::new();
            }
            Ok(found) => found,
        };
        let accounts: BTreeSet<&str> = callers.iter().map(|c| c.email.as_str()).collect();
        log::info!(
            "Vertex AI audit log for {project_id}: {} entr{} read, {} model call(s) from {} service account(s); {} by the \
             Agent Engine service agent and {} by people skipped, {} unreadable",
            counts.read,
            if counts.read == 1 { "y" } else { "ies" },
            counts.calls,
            accounts.len(),
            counts.agent_engine_calls,
            counts.user_calls,
            counts.unparsed
        );
        if counts.capped {
            log::warn!("Vertex AI audit log for {project_id}: stopped at {MAX_ENTRIES} entries; shorten the lookback to read the rest");
        }
        callers.iter().map(|c| record_for(c, project_id)).collect()
    }

    fn record_for(caller: &Caller, project_id: &str) -> Record {
        let models: Vec<&String> = caller.models.iter().collect();
        let account = caller.email.split('@').next().unwrap_or_default();
        Record::Agent(json!({
            "external_id": format!("projects/{project_id}/locations/{}/serviceAccounts/{}", caller.location, caller.email),
            "name": format!("{account} calling {}", models.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", ")),
            "last_seen": pydantic_datetime(caller.last_seen.expect("set by the first call")),
            "llm_models": models.iter().map(|m| json!({"name": m})).collect::<Vec<_>>(),
            "runs_on": "gcp",
            "creation_source": {
                "vendor": VENDOR,
                "address": {"instance": project_id, "scope": caller.location, "resource_kind": RESOURCE_KIND, "resource_id": caller.email},
                "observations": {"occurrences": [], "permissions": [], "service_names": []},
                "type": "CLOUD",
            },
        }))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_filter_names_the_model_calls_since_the_lookback() {
            let now = DateTime::parse_from_rfc3339("2026-01-31T00:00:00.5Z").unwrap().to_utc();
            assert_eq!(
                filter("p", since(0, now)),
                "logName=\"projects/p/logs/cloudaudit.googleapis.com%2Fdata_access\" AND \
                 protoPayload.serviceName=\"aiplatform.googleapis.com\" AND \
                 protoPayload.methodName:(\"PredictionService.GenerateContent\" OR \
                 \"PredictionService.StreamGenerateContent\" OR \"PredictionService.Predict\" OR \
                 \"PredictionService.RawPredict\" OR \"PredictionService.StreamRawPredict\" OR \
                 \"PredictionService.DirectPredict\" OR \"PredictionService.ServerStreamingPredict\") AND \
                 timestamp>=\"2026-01-01T00:00:00.500000+00:00\""
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_error_reads_as_genai_raises_it() {
        let body = "{\n  \"error\": {\n    \"code\": 403,\n    \"message\": \"Permission 'aiplatform.reasoningEngines.list' denied\",\n    \"status\": \"PERMISSION_DENIED\"\n  }\n}\n";
        let e = api_error(403, "Forbidden", body);
        assert_eq!(
            e.to_string(),
            "ClientError: 403 PERMISSION_DENIED. {'error': {'code': 403, 'message': \"Permission \
             'aiplatform.reasoningEngines.list' denied\", 'status': 'PERMISSION_DENIED'}}"
        );
        assert_eq!(e.code(), "permission_denied");
        assert_eq!(api_error(502, "Bad Gateway", "oops").to_string(), "ServerError: 502 Bad Gateway. {'message': 'oops', 'status': 'Bad Gateway'}");
    }

    #[test]
    fn records_copy_the_resource_name_and_skip_what_cannot_be_addressed() {
        let settings = Settings { project_id: "my-proj".into(), location: "us-central1".into(), read_audit_logs: false };
        let engine = json!({"name": "projects/123/locations/us-central1/reasoningEngines/456", "createTime": "2025-01-02T03:04:05.123456789Z"});
        let Some(Record::Agent(record)) = record_for(&engine, &settings) else { panic!() };
        assert_eq!(record["name"], "456");
        assert_eq!(record["last_seen"], "2025-01-02T03:04:05.123456Z");
        assert_eq!(record["creation_source"]["address"]["instance"], "my-proj");
        assert!(record_for(&json!({"name": "projects/1/reasoningEngines/2", "updateTime": "2025-01-01T00:00:00Z"}), &settings).is_none());
        assert!(record_for(&json!({"name": "projects/1/locations/l/reasoningEngines/2"}), &settings).is_none());
    }
}
