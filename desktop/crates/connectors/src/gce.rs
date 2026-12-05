//! Compute Engine's side of a scan. Port of `discovery/cloud/gce/connector.py` and
//! `client.py`; their module docstrings are the spec.
//!
//! Compute Engine lists the VMs, and each VM's `arthur/` guest attributes carry the
//! collector's `arthur1.` payload; decoding, dating and counting are
//! `cloud::vm_inventory`'s. A VM with guest attributes off, or with OS Config off and
//! nothing written, is named for it rather than read. A source may name projects, or an
//! organization or folders whose active projects Resource Manager lists; under a parent,
//! a refused project is a denied scope and the scan goes on.
//!
//! THREE CALLS, NO SDK: the aggregated instance listing per project, the project's
//! metadata (read only when a VM does not set a flag itself), and `getGuestAttributes`
//! per VM, made one at a time over REST. A 429, a 5xx or a 403 that is a rate limit is
//! retried with `retry.py`'s backoff, up to five attempts.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration as StdDuration,
};

use chrono::{DateTime, Duration, Utc};
use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::Scan,
    py,
    pyjson::{self, PyValue},
    scan::{self as run, Publisher, Record, ScanError},
};
use regex::Regex;
use serde_json::Value;

use crate::{
    cloud::vm_inventory::{
        DENIED_PERMISSION, DENIED_UNREACHABLE, READ_FAILED, ScopeReport, VmInventoryReader, denied, named, parse_selectors,
        report_scope,
    },
    endpoint::{
        records::Device,
        scope::{DeviceScope, parse_group_names},
    },
    gcp_credentials::{self, Credentials, Token},
    google_http::{self, Http},
};

pub const VENDOR: &str = "gcp_compute_engine";
pub const SENSITIVE_FIELDS: &[&str] = &[gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD];
pub const ALLOW_ADC_ENV_VAR: &str = "ARTHUR_ENGINE_GCP_COMPUTE_ENGINE_ALLOW_ADC";
const PROJECT_IDS_FIELD: &str = "project_ids";
const ORGANIZATION_ID_FIELD: &str = "organization_id";
const FOLDER_IDS_FIELD: &str = "folder_ids";
const INCLUDE_LABELS_FIELD: &str = "include_labels";
const EXCLUDE_LABELS_FIELD: &str = "exclude_labels";
pub const GUEST_ATTRIBUTES_DISABLED: &str = "guest-attributes-disabled";
pub const OSCONFIG_DISABLED: &str = "osconfig-disabled";

const COMPUTE_API: &str = "https://compute.googleapis.com/compute/v1";
const RESOURCE_MANAGER_API: &str = "https://cloudresourcemanager.googleapis.com/v3";
const COMPUTE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/compute.readonly";
const CLOUD_PLATFORM_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform.read-only";
const API_NOT_ENABLED_REASON: &str = "accessNotConfigured";
const NAMESPACE: &str = "arthur/";
const GUEST_ATTRIBUTES_FLAG: &str = "enable-guest-attributes";
const OSCONFIG_FLAG: &str = "enable-osconfig";
const PAGE_SIZE: u32 = 500;
const RESOURCE_MANAGER_PAGE_SIZE: u32 = 100;
const RATE_LIMIT_REASONS: [&str; 3] = ["rateLimitExceeded", "userRateLimitExceeded", "RATE_LIMIT_EXCEEDED"];
/// `retry.py`.
const RETRY_STATUSES: [u16; 5] = [429, 500, 502, 503, 504];
const MAX_ATTEMPTS: u32 = 5;

/// `ComputeEngineError`.
#[derive(Debug, Clone)]
pub struct GceError {
    pub message: String,
    pub status: Option<u16>,
    pub reason: Option<String>,
}

/// What a call can end in: Compute Engine's error, judged by the caller, or anything
/// else (a refused credential), which ends the scan.
enum Failure {
    Gce(GceError),
    Scan(ScanError),
}

impl From<GceError> for Failure {
    fn from(e: GceError) -> Self {
        Failure::Gce(e)
    }
}

impl From<ScanError> for Failure {
    fn from(e: ScanError) -> Self {
        Failure::Scan(e)
    }
}

impl From<GceError> for ScanError {
    fn from(e: GceError) -> Self {
        ScanError::Vendor { kind: "ComputeEngineError", message: e.message, status: e.status, code: None }
    }
}

impl From<Failure> for ScanError {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Gce(e) => e.into(),
            Failure::Scan(e) => e,
        }
    }
}

/// `backoff_seconds`.
pub fn backoff_seconds(attempt: u32, retry_after: Option<&str>) -> f64 {
    if let Some(seconds) = retry_after.and_then(|r| py::strip(r).parse::<f64>().ok()) {
        return seconds.min(30.0);
    }
    let window = (2f64.powi(attempt as i32 - 1)).min(30.0);
    rand::random::<f64>() * window
}

/// One VM as the listing returned it.
#[derive(Debug, Clone)]
struct Instance {
    project: String,
    zone: String,
    id: String,
    name: String,
    status: String,
    /// In the order the listing gave them.
    labels: Vec<(String, String)>,
    guest_attributes_flag: Option<String>,
    osconfig_flag: Option<String>,
}

/// `ComputeEngineClient`: one call at a time, the token minted at the first.
struct Client {
    http: Http,
    credentials: Credentials,
    scopes: Vec<&'static str>,
    token: RefCell<Option<Token>>,
}

/// `str(value)` of a JSON value; absent and null read as empty, as `value or ''` does.
fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "True" } else { "False" }.into(),
        Some(other) => google_http::py_str(other),
    }
}

/// Python truthiness, for `value or ...`.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Bool(b)) => *b,
        Some(Value::Array(l)) => !l.is_empty(),
        Some(Value::Object(d)) => !d.is_empty(),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
    }
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn items(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// The keys of the object at `path` in a JSON text, in the order the text has them
/// (`serde_json` here sorts them, and the listing's zones are read in Google's order).
fn ordered_keys(raw: &str, path: &[&str]) -> Vec<String> {
    let Ok(mut value) = pyjson::loads(raw.as_bytes()) else { return Vec::new() };
    for key in path {
        value = match value {
            PyValue::Dict(mut map) => map.swap_remove(*key).unwrap_or(PyValue::None),
            _ => PyValue::None,
        };
    }
    match value {
        PyValue::Dict(map) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// `_metadata_value`: one key's value from `{"items": [{"key", "value"}]}`.
fn metadata_value(metadata: Option<&Value>, key: &str) -> Option<String> {
    let metadata = metadata.filter(|m| truthy(Some(m)))?;
    for item in items(get(metadata, "items")) {
        if get(item, "key").and_then(Value::as_str) == Some(key) {
            let value = get(item, "value");
            return Some(if truthy(value) { text(value) } else { String::new() });
        }
    }
    None
}

/// `_segment`: one path segment, quoted, a domain-scoped project's colon kept.
fn segment(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Google's reasons on an error body, in the order it gave them.
fn reasons(body: &str) -> Vec<String> {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let error = &parsed["error"];
    let mut found: Vec<String> = Vec::new();
    for key in ["errors", "details"] {
        for e in error[key].as_array().into_iter().flatten() {
            if let Some(r) = e["reason"].as_str().filter(|r| !r.is_empty()) {
                found.push(r.to_string());
            }
        }
    }
    found
}

/// `_google_message`.
fn google_message(body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = match &parsed["error"]["message"] {
        Value::Null => String::new(),
        Value::String(s) => py::strip(s).to_string(),
        other => other.to_string(),
    };
    if message.is_empty() { String::new() } else { format!(": {}", message.chars().take(300).collect::<String>()) }
}

impl Client {
    fn token(&self) -> Result<String, ScanError> {
        if let Some(token) = self.token.borrow().as_ref() {
            return Ok(token.access_token.clone());
        }
        let token = self.credentials.token_with_scopes(&self.http, &self.scopes)?;
        let access = token.access_token.clone();
        *self.token.borrow_mut() = Some(token);
        Ok(access)
    }

    /// `_get`: the body, None for a 404 a caller allows, or `ComputeEngineError`.
    fn get(&self, url: &str, params: &[(&str, String)], missing_ok: bool) -> Result<Option<(Value, String)>, Failure> {
        let (api, path) = match url.strip_prefix(RESOURCE_MANAGER_API) {
            Some(path) => ("Resource Manager", path),
            None => ("Compute Engine", url.strip_prefix(COMPUTE_API).unwrap_or(url)),
        };
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", google_http::encode(v))).collect();
        let full = if query.is_empty() { url.to_string() } else { format!("{url}?{}", query.join("&")) };
        let mut last = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            let token = self.token()?;
            let auth = format!("Bearer {token}");
            let quota = self.token.borrow().as_ref().and_then(|t| t.quota_project.clone());
            let mut headers = vec![("Authorization", auth.as_str())];
            if let Some(project) = &quota {
                headers.push(("x-goog-user-project", project.as_str()));
            }
            let response = match self.http.get(&full, &headers) {
                Ok(r) => r,
                Err(e) => {
                    if attempt == MAX_ATTEMPTS {
                        return Err(GceError { message: format!("{api} GET {path} unreachable: {e}"), status: None, reason: None }.into());
                    }
                    last = "ConnectionError".into();
                    std::thread::sleep(StdDuration::from_secs_f64(backoff_seconds(attempt, None)));
                    continue;
                }
            };
            if response.status == 200 {
                return match serde_json::from_str::<Value>(&response.body) {
                    Ok(body) => Ok(Some((body, response.body))),
                    Err(_) => Err(GceError {
                        message: format!("{api} GET {path} answered HTTP 200 with a body that is not JSON"),
                        status: None,
                        reason: None,
                    }
                    .into()),
                };
            }
            if response.status == 404 && missing_ok {
                return Ok(None);
            }
            let found = reasons(&response.body);
            let rate_limited = response.status == 403 && found.iter().any(|r| RATE_LIMIT_REASONS.contains(&r.as_str()));
            if (RETRY_STATUSES.contains(&response.status) || rate_limited) && attempt < MAX_ATTEMPTS {
                std::thread::sleep(StdDuration::from_secs_f64(backoff_seconds(attempt, None)));
                last = format!("HTTP {}", response.status);
                continue;
            }
            return Err(GceError {
                message: format!("{api} GET {path} failed with HTTP {}{}", response.status, google_message(&response.body)),
                status: Some(if rate_limited { 429 } else { response.status }),
                reason: found.into_iter().next(),
            }
            .into());
        }
        Err(GceError { message: format!("{api} GET {path} still failing after {MAX_ATTEMPTS} attempts ({last})"), status: None, reason: None }
            .into())
    }

    /// One page of the project's VMs, and the next page's token.
    fn instances_page(&self, project: &str, token: Option<&str>) -> Result<(Vec<Instance>, Option<String>), Failure> {
        let url = format!("{COMPUTE_API}/projects/{}/aggregated/instances", segment(project));
        let mut params = vec![("maxResults", PAGE_SIZE.to_string()), ("returnPartialSuccess", "true".to_string())];
        if let Some(t) = token {
            params.push(("pageToken", t.to_string()));
        }
        let (page, raw) = self.get(&url, &params, false)?.unwrap_or_default();
        let unreachable = items(get(&page, "unreachables"));
        if !unreachable.is_empty() {
            log::warn!(
                "Compute Engine could not list VMs in {} of project {project} ({}); VMs there are missing from this scan",
                unreachable.len(),
                unreachable.iter().map(|u| text(Some(u))).collect::<Vec<_>>().join(", ")
            );
        }
        let mut out = Vec::new();
        if let Some(scoped) = get(&page, "items").and_then(Value::as_object) {
            for scope in ordered_keys(&raw, &["items"]).iter().filter_map(|k| scoped.get(k)) {
                for raw in items(get(scope, "instances")) {
                    let zone = text(get(raw, "zone"));
                    let labels = match get(raw, "labels").and_then(Value::as_object) {
                        Some(l) => l.iter().map(|(k, v)| (k.clone(), if truthy(Some(v)) { text(Some(v)) } else { String::new() })).collect(),
                        None => Vec::new(),
                    };
                    out.push(Instance {
                        project: project.to_string(),
                        zone: zone.rsplit('/').next().unwrap_or_default().to_string(),
                        id: text(get(raw, "id")),
                        name: text(get(raw, "name")),
                        status: text(get(raw, "status")),
                        labels,
                        guest_attributes_flag: metadata_value(get(raw, "metadata"), GUEST_ATTRIBUTES_FLAG),
                        osconfig_flag: metadata_value(get(raw, "metadata"), OSCONFIG_FLAG),
                    });
                }
            }
        }
        let next = get(&page, "nextPageToken").filter(|t| truthy(Some(t))).map(|t| text(Some(t)));
        Ok((out, next))
    }

    /// `_listed`: one Resource Manager listing under `parent`, every page.
    fn listed(&self, kind: &str, parent: &str) -> Result<Vec<Value>, Failure> {
        let url = format!("{RESOURCE_MANAGER_API}/{kind}");
        let mut found = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut params = vec![("parent", parent.to_string()), ("pageSize", RESOURCE_MANAGER_PAGE_SIZE.to_string())];
            if let Some(t) = &token {
                params.push(("pageToken", t.clone()));
            }
            let (page, _) = self.get(&url, &params, false)?.unwrap_or_default();
            found.extend(items(get(&page, kind)).iter().cloned());
            match get(&page, "nextPageToken").filter(|t| truthy(Some(t))) {
                Some(t) => token = Some(text(Some(t))),
                None => return Ok(found),
            }
        }
    }

    /// `projects_under`: every active project under `parent`, folders walked depth first.
    fn projects_under(&self, parent: &str) -> Result<Vec<String>, Failure> {
        let mut out = Vec::new();
        for project in self.listed("projects", parent)? {
            if text(get(&project, "state")) == "ACTIVE" && truthy(get(&project, "projectId")) {
                out.push(text(get(&project, "projectId")));
            }
        }
        for folder in self.listed("folders", parent)? {
            let state = get(&folder, "state").map_or("ACTIVE".to_string(), |s| text(Some(s)));
            if state == "ACTIVE" && truthy(get(&folder, "name")) {
                out.extend(self.projects_under(&text(get(&folder, "name")))?);
            }
        }
        Ok(out)
    }

    /// `project_flags`: the project's two metadata flags, each None when unset.
    fn project_flags(&self, project: &str) -> Result<HashMap<&'static str, Option<String>>, Failure> {
        let (body, _) = self.get(&format!("{COMPUTE_API}/projects/{}", segment(project)), &[], false)?.unwrap_or_default();
        let metadata = get(&body, "commonInstanceMetadata");
        Ok([GUEST_ATTRIBUTES_FLAG, OSCONFIG_FLAG].into_iter().map(|k| (k, metadata_value(metadata, k))).collect())
    }

    /// `guest_attributes`: the VM's `arthur/` values, or None when it has none.
    fn guest_attributes(&self, instance: &Instance) -> Result<Option<Vec<(String, Option<String>)>>, Failure> {
        let url = format!(
            "{COMPUTE_API}/projects/{}/zones/{}/instances/{}/getGuestAttributes",
            segment(&instance.project),
            segment(&instance.zone),
            segment(&instance.name)
        );
        let Some((body, _)) = self.get(&url, &[("queryPath", NAMESPACE.to_string())], true)? else { return Ok(None) };
        let value = get(&body, "queryValue").filter(|v| truthy(Some(v)));
        let mut out: Vec<(String, Option<String>)> = Vec::new();
        for item in value.map(|v| items(get(v, "items"))).unwrap_or_default() {
            let key = format!("{}/{}", text(get(item, "namespace")), text(get(item, "key")));
            let v = get(item, "value");
            let v = if truthy(v) { text(v) } else { String::new() };
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = Some(v),
                None => out.push((key, Some(v))),
            }
        }
        Ok(Some(out))
    }
}

struct Settings {
    project_ids: Vec<String>,
    include_labels: Vec<String>,
    exclude_labels: Vec<String>,
    organization_id: Option<String>,
    folder_ids: Vec<String>,
}

impl Settings {
    fn parents(&self) -> Vec<String> {
        let mut out: Vec<String> = self.organization_id.iter().map(|o| format!("organizations/{o}")).collect();
        out.extend(self.folder_ids.iter().map(|f| format!("folders/{f}")));
        out
    }

    fn scopes(&self) -> Vec<&'static str> {
        let mut scopes = vec![COMPUTE_READONLY_SCOPE];
        if !self.parents().is_empty() {
            scopes.push(CLOUD_PLATFORM_READONLY_SCOPE);
        }
        scopes
    }
}

/// `settings_from`.
fn settings_from(fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let get = |k: &str| fields.get(k).map(String::as_str);
    let projects = parse_group_names(get(PROJECT_IDS_FIELD));
    let organization = Some(py::strip(get(ORGANIZATION_ID_FIELD).unwrap_or_default()).to_string()).filter(|o| !o.is_empty());
    let folders = parse_group_names(get(FOLDER_IDS_FIELD));
    if projects.is_empty() && organization.is_none() && folders.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Compute Engine source names nothing to scan: set '{PROJECT_IDS_FIELD}', '{ORGANIZATION_ID_FIELD}' or \
             '{FOLDER_IDS_FIELD}'. They are source fields, not secrets."
        )));
    }
    let project_id = Regex::new(r"^(?:[a-z0-9.-]+:)?[a-z][a-z0-9-]{4,28}[a-z0-9]$").unwrap();
    let bad: Vec<String> = projects.iter().filter(|p| !project_id.is_match(p)).map(|p| py::repr(p)).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Compute Engine source's '{PROJECT_IDS_FIELD}' has value(s) that are not GCP project IDs: {}. A project ID \
             is 6 to 30 lowercase letters, digits and hyphens, not the project's name or number.",
            bad.join(", ")
        )));
    }
    let number = Regex::new(r"^[0-9]{1,30}$").unwrap();
    let bad: Vec<String> =
        organization.iter().chain(&folders).filter(|n| !number.is_match(n)).map(|n| py::repr(n)).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Compute Engine source's '{ORGANIZATION_ID_FIELD}' or '{FOLDER_IDS_FIELD}' has value(s) that are not \
             organization or folder numbers: {}. Use the number alone, without an organizations/ or folders/ prefix.",
            bad.join(", ")
        )));
    }
    let label_key = Regex::new(r"^[a-z][a-z0-9_-]{0,62}$").unwrap();
    let labels = |field: &str| {
        parse_selectors(
            get(field),
            field,
            "Compute Engine source",
            "label",
            |key| label_key.is_match(key),
            "A label key starts with a lowercase letter and holds lowercase letters, digits, '_' and '-'.",
        )
    };
    Ok(Settings {
        project_ids: projects,
        include_labels: labels(INCLUDE_LABELS_FIELD)?,
        exclude_labels: labels(EXCLUDE_LABELS_FIELD)?,
        organization_id: organization,
        folder_ids: folders,
    })
}

/// Run one (source, config) of vendor `gcp_compute_engine` to its outcome. Blocking.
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
    let result = self::scan(&mut publisher, Utc::now());
    run::finish(publisher, result, emit_scan_outcomes)
}

/// `_flag_on`: `TRUE`, however cased. Unset is off.
fn flag_on(flag: Option<&str>) -> bool {
    py::strip(flag.unwrap_or_default()).to_lowercase() == "true"
}

struct State<'p, 'a, 'm> {
    publisher: &'p mut Publisher<'a>,
    client: Client,
    scope: DeviceScope,
    reader: VmInventoryReader<'m>,
    project_flags: HashMap<String, Result<HashMap<&'static str, Option<String>>, GceError>>,
    carried: BTreeSet<String>,
    stopped_early: bool,
    now: DateTime<Utc>,
}

impl State<'_, '_, '_> {
    fn unreadable(&mut self, device: &Device, reason: &str) {
        if let Some(coverage) = self.publisher.device_coverage_mut() {
            coverage.count_unreadable(reason, Some(device.unreadable(reason)));
        }
    }

    /// `flag`: the VM's own value for the key, else its project's, read once.
    fn flag(&mut self, instance: &Instance, key: &'static str, own: Option<&String>) -> Result<Option<String>, Failure> {
        if let Some(own) = own {
            return Ok(Some(own.clone()));
        }
        if !self.project_flags.contains_key(&instance.project) {
            let answer = match self.client.project_flags(&instance.project) {
                Ok(flags) => Ok(flags),
                Err(Failure::Gce(e)) => Err(e),
                Err(other) => return Err(other),
            };
            self.project_flags.insert(instance.project.clone(), answer);
        }
        match &self.project_flags[&instance.project] {
            Ok(flags) => Ok(flags[key].clone()),
            Err(e) => Err(Failure::Gce(e.clone())),
        }
    }

    /// `osconfig_off`: never a new way to fail, except a refused credential.
    fn osconfig_off(&mut self, instance: &Instance) -> Result<bool, Failure> {
        let first = instance.osconfig_flag.is_none() && !self.project_flags.contains_key(&instance.project);
        match self.flag(instance, OSCONFIG_FLAG, instance.osconfig_flag.as_ref()) {
            Ok(value) => Ok(!flag_on(value.as_deref())),
            Err(Failure::Gce(e)) if e.status != Some(401) => {
                if first {
                    log::warn!(
                        "projects/{}: project metadata not read ({}). A VM there that does not set enable-osconfig itself \
                         is counted as never-reported rather than {OSCONFIG_DISABLED}.",
                        instance.project,
                        e.message
                    );
                }
                Ok(false)
            }
            Err(other) => Err(other),
        }
    }
}

/// `_device_for`.
fn device_for(instance: &Instance) -> Device {
    Device {
        device_key: instance.id.clone(),
        name: (!instance.name.is_empty()).then(|| instance.name.clone()),
        platform: Some("linux".into()),
        group_ids: instance.labels.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        runs_on: "gcp",
        address_scope: Some(format!("{}/{}", instance.project, instance.zone)),
        ..Default::default()
    }
}

/// `ComputeEngineConnector.scan`.
fn scan(publisher: &mut Publisher<'_>, now: DateTime<Utc>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let settings = settings_from(&scan.source_fields)?;
    let configured =
        gcp_credentials::service_account_credentials(&scan.credentials, "Compute Engine source", ALLOW_ADC_ENV_VAR)?;
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;
    let http = Http::new();
    let using = if configured.is_some() { "the source's service account key" } else { "Application Default Credentials" };
    // `authorized_session`: ADC resolved now, its token minted at the first call.
    let credentials = match configured {
        Some(c) => c,
        None => gcp_credentials::application_default(&http).map_err(|e| {
            ScanError::Configuration(format!(
                "Compute Engine source has no '{}', and this engine has no Application Default Credentials to use \
                 instead: {}",
                gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD,
                e.message()
            ))
        })?,
    };
    let client = Client { http, credentials, scopes: settings.scopes(), token: RefCell::new(None) };
    let scope = DeviceScope::of_pairs(&settings.include_labels, &settings.exclude_labels);
    publisher.set_device_coverage(scope.new_coverage());
    let since = (scan.lookback_hours > 0).then(|| now - Duration::hours(scan.lookback_hours));

    // Named projects first, then each parent's, each once.
    let mut projects: Vec<(String, bool)> = settings.project_ids.iter().map(|p| (p.clone(), false)).collect();
    let parents = settings.parents();
    for parent in &parents {
        for project in client.projects_under(parent).map_err(ScanError::from)? {
            if !projects.iter().any(|(p, _)| *p == project) {
                projects.push((project, true));
            }
        }
    }
    let enumerated = projects.iter().filter(|(_, listed)| *listed).count();
    log::info!(
        "Compute Engine scan starting against {} project(s){}, catalog {}, {} agent(s), scope: {}, using {using}.",
        projects.len(),
        if parents.is_empty() { String::new() } else { format!(" ({enumerated} under {})", parents.join(", ")) },
        matcher.catalog_sha(),
        matcher.agent_count(),
        scope.describe()
    );
    if projects.is_empty() {
        log::warn!(
            "Compute Engine scan found no active project under {}. Nothing can be read, so this is the parent, or the \
             credential's view of it, and not a fleet without VMs.",
            parents.join(", ")
        );
    }
    let mut state = State {
        publisher,
        client,
        scope,
        reader: VmInventoryReader::new(&matcher, VENDOR, since),
        project_flags: HashMap::new(),
        carried: BTreeSet::new(),
        stopped_early: false,
        now,
    };
    let mut denied_scopes: Vec<(String, &'static str)> = Vec::new();
    let mut without_api: Vec<String> = Vec::new();
    for (project, listed) in &projects {
        match scan_project(&mut state, project) {
            Ok(()) => {}
            Err(Failure::Scan(e)) => return Err(e),
            Err(Failure::Gce(e)) => {
                if !listed || e.status == Some(401) {
                    return Err(e.into());
                }
                if e.status == Some(403) && e.reason.as_deref() == Some(API_NOT_ENABLED_REASON) {
                    without_api.push(project.clone());
                } else {
                    let reason = if e.status == Some(403) { DENIED_PERMISSION } else { DENIED_UNREACHABLE };
                    log::warn!("projects/{project}: not read ({reason}): {}", e.message);
                    denied_scopes.push((format!("projects/{project}"), reason));
                    state.publisher.set_denied_scopes(denied_scopes.iter().map(|(s, r)| denied(s, r)).collect());
                }
            }
        }
        if state.stopped_early {
            break;
        }
    }
    let coverage = state.publisher.device_coverage_mut().cloned().unwrap_or_default();
    if state.stopped_early {
        log::info!("Compute Engine scan stopped early on request after {} VM(s)", coverage.devices_read);
    }
    let refused: Vec<String> = denied_scopes.iter().map(|(s, _)| s.clone()).collect();
    if !parents.is_empty() {
        log::info!(
            "Compute Engine scope: {enumerated} project(s) under {}; {} without the Compute Engine API{}; {} refused{}",
            parents.join(", "),
            without_api.len(),
            named(&without_api),
            refused.len(),
            named(&refused)
        );
    }
    if !denied_scopes.is_empty() && denied_scopes.len() == projects.len() - without_api.len() {
        let all_permission = denied_scopes.iter().all(|(_, r)| *r == DENIED_PERMISSION);
        return Err(GceError {
            message: format!(
                "Compute Engine scan was refused every project it could read ({}{}). Check the credential's \
                 roles/compute.viewer on the organization or folder.",
                refused.len(),
                named(&refused)
            ),
            status: all_permission.then_some(403),
            reason: None,
        }
        .into());
    }
    state.reader.log_summary(&coverage, "Compute Engine", "VM", "gce.md, section 06");
    report_scope(
        &state.scope,
        &coverage,
        &state.carried,
        state.stopped_early,
        &ScopeReport { provider: "Compute Engine", noun: "VM", selector: "label", fields: "include_labels and exclude_labels" },
    );
    if coverage.devices_in_scope > 0 && coverage.devices_decoded == 0 {
        log::warn!(
            "Compute Engine scan decoded 0 of {} VM(s). This reads as a clean fleet and is almost never one.",
            coverage.devices_in_scope
        );
    }
    Ok(())
}

/// `_scan_project`: one project's VMs, a refusal ending it for the caller to judge.
fn scan_project(state: &mut State<'_, '_, '_>, project: &str) -> Result<(), Failure> {
    let mut token: Option<String> = None;
    loop {
        let (instances, next) = state.client.instances_page(project, token.as_deref())?;
        for instance in &instances {
            read_instance(state, instance)?;
            if state.publisher.should_stop() {
                state.stopped_early = true;
                return Ok(());
            }
        }
        match next {
            Some(t) => token = Some(t),
            None => return Ok(()),
        }
    }
}

fn read_instance(state: &mut State<'_, '_, '_>, instance: &Instance) -> Result<(), Failure> {
    let mut device = device_for(instance);
    state.carried.extend(device.group_ids.iter().cloned());
    let admitted = match state.publisher.device_coverage_mut() {
        Some(coverage) => state.scope.admit(&device, coverage),
        None => true,
    };
    if !admitted {
        return Ok(());
    }
    let guest = state.flag(instance, GUEST_ATTRIBUTES_FLAG, instance.guest_attributes_flag.as_ref())?;
    if !flag_on(guest.as_deref()) {
        state.unreadable(&device, GUEST_ATTRIBUTES_DISABLED);
        return Ok(());
    }
    let attributes = match state.client.guest_attributes(instance) {
        Ok(attributes) => attributes,
        Err(Failure::Gce(e)) if matches!(e.status, Some(401 | 403)) => return Err(Failure::Gce(e)),
        Err(Failure::Gce(e)) => {
            log::warn!("{}: guest attributes not read ({})", device.device_key, e.message);
            state.unreadable(&device, READ_FAILED);
            return Ok(());
        }
        Err(other) => return Err(other),
    };
    if attributes.is_none() && state.osconfig_off(instance)? {
        state.unreadable(&device, OSCONFIG_DISABLED);
        return Ok(());
    }
    device.attributes = attributes.unwrap_or_default();
    let now = state.now;
    let running = instance.status == "RUNNING";
    let Some(coverage) = state.publisher.device_coverage_mut() else { return Ok(()) };
    let records = state.reader.read(coverage, &device, (!running).then_some(instance.status.as_str()), now)?;
    if !records.is_empty() {
        state.publisher.publish(records.into_iter().map(Record::Agent).collect())?;
    }
    Ok(())
}
