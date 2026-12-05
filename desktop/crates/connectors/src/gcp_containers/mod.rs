//! Cloud Run and GKE's side of a scan: container runtime inventory on Google Cloud. Port
//! of `discovery/cloud/gcp_containers/connector.py` and `client.py`; their docstrings
//! are the spec.
//!
//! Lists every Cloud Run service and job and every GKE workload in the configured
//! projects, and reports those whose image is an agent's in the catalog, whose own
//! service account called a Vertex AI model (read off each project's Data Access audit
//! log with `gcp_vertex`'s reader), or every one with `report_all_workloads`. A listing
//! refused is a denied scope and the scan goes on; a refused credential (401) ends it,
//! and a scan that could list nothing fails with the first refusal. Everything is
//! collected before the first batch.
//!
//! DIFFERENCES. The access token is minted once, before the first call, where google-auth's
//! `AuthorizedSession` mints it on the first call; a refusal fails the scan the same way.
//! As there, a 401 re-mints it and sends again, twice at most, on Google's APIs and on
//! GKE's Kubernetes API. The audit log is read with the current token rather than a second
//! session's, and a 401 there is not retried.

mod workloads;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::Utc;
use regex::Regex;
use serde_json::{Map, Value, json};

use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::{isoformat_utc, pydantic_datetime},
};
use workloads::{CLOUD_RUN_JOB, CLOUD_RUN_SERVICE, ClusterIdentity, Selected, Workload};

use crate::gcp_credentials::{self, Token};
use crate::gcp_vertex::audit;
use crate::google_http::Http;
use crate::kube::{self, Failure, Flavour, K8S_KINDS, Kube, KubeError};

pub const VENDOR: &str = "gcp_containers";
pub const SENSITIVE_FIELDS: &[&str] = &[gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD];
const PROJECT_IDS_FIELD: &str = "project_ids";
const REGIONS_FIELD: &str = "regions";
const REPORT_ALL_FIELD: &str = "report_all_workloads";
pub const ALLOW_ADC_ENV_VAR: &str = "ARTHUR_ENGINE_GCP_CONTAINERS_ALLOW_ADC";
const BATCH_SIZE: usize = 100;
const GCP_PROJECT_ID: &str = r"^(?:[a-z0-9.-]+:)?[a-z][a-z0-9-]{4,28}[a-z0-9]$";
const RUN_V1_API: &str = "https://run.googleapis.com/v1";
const RUN_V2_API: &str = "https://run.googleapis.com/v2";
const CONTAINER_API: &str = "https://container.googleapis.com/v1";
const RESOURCE_MANAGER_API: &str = "https://cloudresourcemanager.googleapis.com/v1";
const PAGE_SIZE: usize = 500;
const MAX_PAGES: usize = 1000;
const DENIED_PERMISSION: &str = "permission_denied";
const DENIED_UNREACHABLE: &str = "unreachable";

struct Settings {
    project_ids: Vec<String>,
    regions: Vec<String>,
    report_all_workloads: bool,
}

/// `GcpContainersError`.
#[derive(Debug, Clone)]
struct GcpError {
    message: String,
    status: Option<u16>,
}

impl From<GcpError> for ScanError {
    fn from(e: GcpError) -> Self {
        ScanError::Vendor { kind: "GcpContainersError", message: e.message, status: e.status, code: None }
    }
}

impl From<KubeError> for GcpError {
    fn from(e: KubeError) -> Self {
        GcpError { message: e.message, status: e.status }
    }
}

/// Why a call returned nothing.
enum Fail {
    Gcp(GcpError),
    /// `ScanStopped`.
    Stopped,
}

impl From<GcpError> for Fail {
    fn from(e: GcpError) -> Self {
        Fail::Gcp(e)
    }
}

impl From<Failure> for Fail {
    fn from(f: Failure) -> Self {
        match f {
            Failure::Error(e) => Fail::Gcp(e.into()),
            Failure::Stopped => Fail::Stopped,
        }
    }
}

/// Why the scan stopped short.
enum Stop {
    Requested,
    Failed(ScanError),
}

fn parse_names(value: Option<&String>) -> Vec<String> {
    kube::dedupe(value.map(String::as_str).unwrap_or("").split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string))
}

/// `_is_region`.
fn is_region(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    parts.len() >= 2
        && parts.iter().filter(|p| !digits(p)).all(|p| {
            !p.is_empty()
                && p.chars().all(char::is_alphanumeric)
                && p.chars().any(char::is_lowercase)
                && !p.chars().any(char::is_uppercase)
        })
        && parts.last().and_then(|p| p.chars().last()).is_some_and(|c| c.is_ascii_digit())
}

/// `settings_from`.
fn settings_from(fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let projects = parse_names(fields.get(PROJECT_IDS_FIELD));
    if projects.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Cloud Run and GKE source is missing required field '{PROJECT_IDS_FIELD}'. It is a source field, not a secret."
        )));
    }
    let pattern = Regex::new(GCP_PROJECT_ID).unwrap();
    let bad: Vec<String> = projects.iter().filter(|p| !pattern.is_match(p)).map(|p| deckard_core::py::repr(p)).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Cloud Run and GKE source's '{PROJECT_IDS_FIELD}' has value(s) that are not GCP project IDs: {}. A project ID \
             is 6 to 30 lowercase letters, digits and hyphens, not the project's name or number.",
            bad.join(", ")
        )));
    }
    let regions = parse_names(fields.get(REGIONS_FIELD));
    let bad: Vec<String> = regions.iter().filter(|r| !is_region(r)).map(|r| deckard_core::py::repr(r)).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Cloud Run and GKE source's '{REGIONS_FIELD}' has value(s) that are not Cloud Run regions: {}. Use ids such \
             as us-central1, or leave it empty for every region.",
            bad.join(", ")
        )));
    }
    let raw = deckard_core::py::strip(fields.get(REPORT_ALL_FIELD).map(String::as_str).unwrap_or_default()).to_lowercase();
    let report_all_workloads = match raw.as_str() {
        "true" | "1" | "yes" => true,
        "false" | "0" | "no" | "" => false,
        _ => {
            return Err(ScanError::Configuration(format!(
                "Cloud Run and GKE source's '{REPORT_ALL_FIELD}' must be true or false."
            )));
        }
    };
    Ok(Settings { project_ids: projects, regions, report_all_workloads })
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

/// `GcpContainersClient`: one scan's Google reads, one call at a time.
struct Client<'s> {
    http: Http,
    credentials: gcp_credentials::Credentials,
    token: std::cell::RefCell<Token>,
    should_stop: &'s dyn Fn() -> bool,
}

impl Client<'_> {
    /// A fresh token, as `AuthorizedSession` mints one when a call answers 401.
    fn refresh(&self) -> Result<String, Fail> {
        let token = self
            .credentials
            .token(&self.http)
            .map_err(|e| GcpError { message: e.message().to_string(), status: Some(401) })?;
        let bearer = token.access_token.clone();
        *self.token.borrow_mut() = token;
        Ok(bearer)
    }

    /// The current access token.
    fn bearer(&self) -> String {
        self.token.borrow().access_token.clone()
    }

    /// One call with the current token; a 401 refreshes it and sends again, twice at most
    /// (google-auth's `AuthorizedSession`).
    fn send(&self, url: &str) -> Result<crate::google_http::Response, String> {
        let mut refreshes = 0;
        loop {
            let token = self.token.borrow();
            let auth = format!("Bearer {}", token.access_token);
            let mut headers = vec![("Authorization", auth.as_str())];
            if let Some(project) = &token.quota_project {
                headers.push(("x-goog-user-project", project.as_str()));
            }
            let response = self.http.get(url, &headers).map_err(|e| e.to_string())?;
            drop(token);
            if response.status == 401 && refreshes < 2 && self.refresh().is_ok() {
                refreshes += 1;
                continue;
            }
            return Ok(response);
        }
    }

    /// `_get`, for Google's APIs.
    fn get(&self, url: &str, params: &[(&str, String)]) -> Result<Map<String, Value>, Fail> {
        let path = kube::path_of(url);
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", crate::google_http::encode(v))).collect();
        let full = if query.is_empty() { url.to_string() } else { format!("{url}?{}", query.join("&")) };
        let mut last = String::new();
        for attempt in 1..=kube::MAX_ATTEMPTS {
            if (self.should_stop)() {
                return Err(Fail::Stopped);
            }
            let response = match self.send(&full) {
                Ok(r) => r,
                Err(e) => {
                    if attempt == kube::MAX_ATTEMPTS {
                        return Err(GcpError { message: format!("GET {path} unreachable: {e}"), status: None }.into());
                    }
                    last = "ConnectionError".into();
                    std::thread::sleep(kube::backoff(attempt, None));
                    continue;
                }
            };
            if response.status == 200 {
                return match serde_json::from_str::<Value>(&response.body) {
                    Ok(Value::Object(map)) => Ok(map),
                    Ok(_) => Err(GcpError {
                        message: format!("GET {path} answered HTTP 200 with a body that is not an object"),
                        status: Some(200),
                    }
                    .into()),
                    Err(_) => Err(GcpError {
                        message: format!("GET {path} answered HTTP 200 with a body that is not JSON"),
                        status: Some(200),
                    }
                    .into()),
                };
            }
            let rate_limited = response.status == 403 && kube::is_rate_limit(&response.body);
            if (kube::RETRY_STATUSES.contains(&response.status) || rate_limited) && attempt < kube::MAX_ATTEMPTS {
                std::thread::sleep(kube::backoff(attempt, None));
                last = format!("HTTP {}", response.status);
                continue;
            }
            return Err(GcpError {
                message: format!("GET {path} failed with HTTP {}{}", response.status, kube::message(&response.body, Flavour::Gke)),
                status: Some(if rate_limited { 429 } else { response.status }),
            }
            .into());
        }
        Err(GcpError { message: format!("GET {path} still failing after {} attempts ({last})", kube::MAX_ATTEMPTS), status: None }
            .into())
    }

    /// `_google_pages`.
    fn pages(&self, url: &str, key: &str) -> Result<Vec<Value>, Fail> {
        let mut params: Vec<(&str, String)> = vec![("pageSize", PAGE_SIZE.to_string())];
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for _ in 0..MAX_PAGES {
            let page = self.get(url, &params)?;
            if let Some(Value::Array(items)) = page.get(key) {
                out.extend(items.iter().cloned());
            }
            let Some(token) = page.get("nextPageToken").filter(|t| deckard_classify::document::truthy(t)).map(crate::google_http::py_str)
            else {
                return Ok(out);
            };
            if !seen.insert(token.clone()) {
                log::warn!("{} repeated a page token; the listing is incomplete", kube::path_of(url));
                return Ok(out);
            }
            params.retain(|(k, _)| *k != "pageToken");
            params.push(("pageToken", token));
        }
        log::warn!("{} still had pages after {MAX_PAGES}; the listing is incomplete", kube::path_of(url));
        Ok(out)
    }

    fn cloud_run_services(&self, project: &str) -> Result<Vec<Value>, Fail> {
        self.pages(&format!("{RUN_V2_API}/projects/{}/locations/-/services", segment(project)), "services")
    }

    fn cloud_run_regions(&self, project: &str) -> Result<Vec<String>, Fail> {
        let locations = self.pages(&format!("{RUN_V1_API}/projects/{}/locations", segment(project)), "locations")?;
        Ok(locations.iter().filter(|l| kube::get(l, "locationId").is_some()).map(|l| kube::text(l, "locationId")).collect())
    }

    fn cloud_run_jobs(&self, project: &str, region: &str) -> Result<Vec<Value>, Fail> {
        self.pages(&format!("{RUN_V2_API}/projects/{}/locations/{}/jobs", segment(project), segment(region)), "jobs")
    }

    fn gke_clusters(&self, project: &str) -> Result<Vec<Value>, Fail> {
        let body = self.get(&format!("{CONTAINER_API}/projects/{}/locations/-/clusters", segment(project)), &[])?;
        let body = Value::Object(body);
        let missing = kube::list(&body, "missingZones");
        if !missing.is_empty() {
            log::warn!(
                "GKE could not list clusters in {} location(s) of project {project} ({}); workloads there are missing from \
                 this scan",
                missing.len(),
                missing.iter().map(crate::google_http::py_str).collect::<Vec<_>>().join(", ")
            );
        }
        Ok(kube::list(&body, "clusters").to_vec())
    }

    fn project_number(&self, project: &str) -> Result<String, Fail> {
        let body = Value::Object(self.get(&format!("{RESOURCE_MANAGER_API}/projects/{}", segment(project)), &[])?);
        let number = kube::text(&body, "projectNumber");
        if number.is_empty() {
            return Err(GcpError { message: format!("Resource Manager returned no projectNumber for {project}"), status: Some(200) }.into());
        }
        Ok(number)
    }
}

/// `_Reads`: which listings failed, and which parts of the scope they were.
#[derive(Default)]
struct Reads {
    succeeded: usize,
    failures: Vec<GcpError>,
    denied: Vec<(String, &'static str)>,
}

impl Reads {
    /// `failed`: a 401 ends the scan; anything else is logged and denied.
    fn failed(&mut self, what: &str, scope: &str, fail: Fail) -> Result<(), Stop> {
        let e = match fail {
            Fail::Stopped => return Err(Stop::Requested),
            Fail::Gcp(e) => e,
        };
        if e.status == Some(401) {
            return Err(Stop::Failed(e.into()));
        }
        log::warn!("{what} not listed ({}); missing from this scan", e.message);
        let reason = if e.status == Some(403) { DENIED_PERMISSION } else { DENIED_UNREACHABLE };
        self.failures.push(e);
        self.deny(scope, reason);
        Ok(())
    }

    fn deny(&mut self, scope: &str, reason: &'static str) {
        if self.denied.iter().all(|(s, _)| s != scope) {
            self.denied.push((scope.to_string(), reason));
        }
    }
}

/// Run one (source, config) of vendor `gcp_containers` to its outcome. Blocking.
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
    let mut reads = Reads::default();
    let result = self::scan(scan, &mut publisher, &mut reads, should_stop);
    publisher.set_denied_scopes(reads.denied.iter().map(|(scope, reason)| json!({"scope": scope, "reason": reason})).collect());
    run::finish(publisher, result, emit_scan_outcomes)
}

/// `GcpContainersConnector.scan`.
fn scan(
    scan: &Scan,
    publisher: &mut Publisher<'_>,
    reads: &mut Reads,
    stop: Option<deckard_core::registry::StopCheck<'_>>,
) -> Result<(), ScanError> {
    let settings = settings_from(&scan.source_fields)?;
    let configured = gcp_credentials::service_account_credentials(&scan.credentials, "Cloud Run and GKE source", ALLOW_ADC_ENV_VAR)?;
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;
    let http = Http::new();
    let keyed = configured.is_some();
    let credentials = match configured {
        Some(c) => c,
        None => gcp_credentials::application_default(&http).map_err(|e| {
            ScanError::Configuration(format!(
                "Cloud Run and GKE source has no '{}', and this engine has no Application Default Credentials to use \
                 instead: {}",
                gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD,
                e.message()
            ))
        })?,
    };
    log::info!(
        "Cloud Run and GKE scan starting against project(s) {}, catalog {}, using {}; reporting {}. Every workload is \
         listed; the lookback bounds only the audit-log read of AI callers.",
        settings.project_ids.join(", "),
        matcher.catalog_sha(),
        if keyed { "the source's service account key" } else { "Application Default Credentials" },
        if settings.report_all_workloads {
            "every workload"
        } else {
            "workloads whose image is in the catalog or whose service account calls AI"
        }
    );
    // `AuthorizedSession` mints the token on its first call.
    let token = credentials.token(&http)?;
    let should_stop = move || stop.is_some_and(|s| s());
    let client = Client { http, credentials, token: std::cell::RefCell::new(token), should_stop: &should_stop };

    let mut found: Vec<Workload> = Vec::new();
    let mut stopped = false;
    let listing: Result<(), Stop> = (|| {
        for project in &settings.project_ids {
            found.extend(cloud_run(&client, project, &settings, reads)?);
            found.extend(gke(&client, project, reads)?);
        }
        Ok(())
    })();
    match listing {
        Ok(()) => {}
        Err(Stop::Requested) => {
            stopped = true;
            log::info!("Cloud Run and GKE scan stopped early on request after {} workload(s)", found.len());
        }
        Err(Stop::Failed(e)) => return Err(e),
    }

    if !stopped {
        let mut defaults: HashMap<String, Option<String>> = HashMap::new();
        let mut resolved = Vec::new();
        for workload in found.iter().cloned() {
            if !workload.service_accounts.iter().any(|a| a == workloads::DEFAULT_SERVICE_ACCOUNT) {
                resolved.push(workload);
                continue;
            }
            if !defaults.contains_key(&workload.project) {
                match default_account(&client, &workload.project) {
                    Ok(account) => {
                        defaults.insert(workload.project.clone(), account);
                    }
                    Err(Stop::Requested) => {
                        stopped = true;
                        break;
                    }
                    Err(Stop::Failed(e)) => return Err(e),
                }
            }
            let account = defaults[&workload.project].clone();
            resolved.push(workloads::resolve_default_accounts(workload, account.as_deref()));
        }
        // On `ScanStopped` the list comprehension never finished: the workloads stay as
        // they were listed.
        if !stopped {
            found = resolved;
        }
    }

    let mut callers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if !stopped {
        callers = ai_callers(&client, &settings.project_ids, scan.lookback_hours, reads)?;
    }
    let ai: BTreeSet<String> = callers.keys().cloned().collect();
    let selected = workloads::select_workloads(&found, &matcher, &ai, settings.report_all_workloads);
    let sharing = accounts_shared(&found);
    let records: Vec<Record> = selected.iter().filter_map(|s| record_for(s, &callers, &sharing)).collect();
    log_summary(&found, &selected, records.len());
    if stopped {
        publisher.should_stop();
    }
    for chunk in records.chunks(BATCH_SIZE) {
        publisher.publish(chunk.to_vec())?;
    }
    if !stopped && !reads.failures.is_empty() && reads.succeeded == 0 {
        return Err(reads.failures[0].clone().into());
    }
    Ok(())
}

/// The original list, partly resolved, kept in order.
fn cloud_run(client: &Client<'_>, project: &str, settings: &Settings, reads: &mut Reads) -> Result<Vec<Workload>, Stop> {
    let mut out = Vec::new();
    match client.cloud_run_services(project) {
        Ok(services) => {
            reads.succeeded += 1;
            out.extend(cloud_run_workloads(project, &services, CLOUD_RUN_SERVICE));
        }
        Err(e) => reads.failed(
            &format!("Cloud Run services in project {project}"),
            &format!("projects/{project}/cloud-run-services"),
            e,
        )?,
    }
    let regions = if settings.regions.is_empty() {
        match client.cloud_run_regions(project) {
            Ok(r) => r,
            Err(e) => {
                reads.failed(
                    &format!("Cloud Run regions (for jobs) in project {project}"),
                    &format!("projects/{project}/cloud-run-jobs"),
                    e,
                )?;
                return Ok(out);
            }
        }
    } else {
        settings.regions.clone()
    };
    for region in regions {
        match client.cloud_run_jobs(project, &region) {
            Ok(jobs) => {
                reads.succeeded += 1;
                out.extend(cloud_run_workloads(project, &jobs, CLOUD_RUN_JOB));
            }
            Err(e) => reads.failed(
                &format!("Cloud Run jobs in {project}/{region}"),
                &format!("projects/{project}/locations/{region}/cloud-run-jobs"),
                e,
            )?,
        }
    }
    Ok(out)
}

/// `_cloud_run_workloads`.
fn cloud_run_workloads(project: &str, raws: &[Value], kind: &'static str) -> Vec<Workload> {
    let mut out = Vec::new();
    for raw in raws {
        match workloads::cloud_run_workload(project, raw, kind) {
            Some(w) => out.push(w),
            None => log::warn!(
                "Cloud Run returned a {kind} with an unrecognised name {}; skipped",
                raw.get("name").map_or("None".into(), |n| match n {
                    Value::String(s) => deckard_core::py::repr(s),
                    other => crate::google_http::py_str(other),
                })
            ),
        }
    }
    out
}

/// `_gke`.
fn gke(client: &Client<'_>, project: &str, reads: &mut Reads) -> Result<Vec<Workload>, Stop> {
    let clusters = match client.gke_clusters(project) {
        Ok(c) => {
            reads.succeeded += 1;
            c
        }
        Err(e) => {
            reads.failed(&format!("GKE clusters in project {project}"), &format!("projects/{project}/gke-clusters"), e)?;
            return Ok(Vec::new());
        }
    };
    let mut out = Vec::new();
    for cluster in &clusters {
        let name = cluster.get("name").map_or("None".into(), crate::google_http::py_str);
        let location = cluster.get("location").map_or("None".into(), crate::google_http::py_str);
        let label = format!("GKE cluster {project}/{location}/{name}");
        let status = cluster.get("status").filter(|s| !s.is_null());
        if let Some(status) = status
            && !["RUNNING", "RECONCILING", "DEGRADED"].contains(&status.as_str().unwrap_or("\0"))
        {
            log::info!("{label} is {}; not listed", crate::google_http::py_str(status));
            continue;
        }
        let identity = ClusterIdentity::of(cluster);
        match gke_cluster(client, project, cluster, &identity, &label) {
            Ok(found) => {
                out.extend(found);
                reads.succeeded += 1;
            }
            Err(e) => reads.failed(
                &format!("Workloads in {label}"),
                &format!("projects/{project}/locations/{location}/clusters/{name}"),
                e,
            )?,
        }
    }
    Ok(out)
}

/// One cluster's workloads, through `client.kubernetes`.
fn gke_cluster(client: &Client<'_>, project: &str, cluster: &Value, identity: &ClusterIdentity, label: &str) -> Result<Vec<Workload>, Fail> {
    let endpoint = kube::text(cluster, "endpoint");
    let ca_b64 = kube::get(cluster, "masterAuth").map(|m| kube::text(m, "clusterCaCertificate")).unwrap_or_default();
    if endpoint.is_empty() || ca_b64.is_empty() {
        return Err(GcpError { message: "GKE returned no endpoint or cluster CA for the cluster".into(), status: None }.into());
    }
    let ca = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &ca_b64)
        .map_err(|_| GcpError { message: "GKE returned a cluster CA that is not base64".into(), status: None })?;
    let api = Kube::new(format!("https://{endpoint}"), &ca, Flavour::Gke).map_err(|e| GcpError { message: e, status: None })?;
    let mut token = |refresh: bool| -> Result<String, Failure> {
        if !refresh {
            return Ok(client.bearer());
        }
        client.refresh().map_err(|f| match f {
            Fail::Gcp(e) => Failure::Error(KubeError { message: e.message, status: e.status }),
            Fail::Stopped => Failure::Stopped,
        })
    };
    let stop = client.should_stop;
    let annotations = if identity.workload_identity {
        workloads::workload_identity_annotations(&api.items("/api/v1/serviceaccounts", &mut token, stop)?)
    } else {
        HashMap::new()
    };
    let replicasets = match api.items("/apis/apps/v1/replicasets", &mut token, stop) {
        Ok(rs) => Some(kube::deployment_replicasets(&rs)),
        Err(Failure::Stopped) => return Err(Fail::Stopped),
        Err(Failure::Error(e)) if e.status == Some(401) => return Err(Fail::Gcp(e.into())),
        Err(Failure::Error(e)) => {
            log::warn!(
                "ReplicaSets of {label} not read ({}); pods of a ReplicaSet a custom controller owns are folded into it \
                 and not reported",
                e.message
            );
            None
        }
    };
    let mut found = Vec::new();
    for (path, kind, asset_kind) in K8S_KINDS {
        for raw in api.items(path, &mut token, stop)? {
            if let Some(w) = workloads::gke_workload(project, cluster, identity, &annotations, kind, asset_kind, &raw, replicasets.as_ref()) {
                found.push(w);
            }
        }
    }
    Ok(found)
}

/// `_default_account`: the project's Compute Engine default service account, if known.
fn default_account(client: &Client<'_>, project: &str) -> Result<Option<String>, Stop> {
    match client.project_number(project) {
        Ok(number) => Ok(Some(format!("{number}-compute@developer.gserviceaccount.com"))),
        Err(Fail::Stopped) => Err(Stop::Requested),
        Err(Fail::Gcp(e)) if e.status == Some(401) => Err(Stop::Failed(e.into())),
        Err(Fail::Gcp(e)) => {
            log::warn!(
                "Project {project}'s number could not be read ({}); workloads running as the Compute Engine default \
                 service account are reported without it",
                e.message
            );
            Ok(None)
        }
    }
}

/// `_ai_callers`: each service account (lower-cased) that called a Vertex AI model.
fn ai_callers(
    client: &Client<'_>,
    projects: &[String],
    lookback_hours: i64,
    reads: &mut Reads,
) -> Result<BTreeMap<String, BTreeSet<String>>, ScanError> {
    let since = audit::since(lookback_hours, Utc::now());
    let mut models: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for project in projects {
        if (client.should_stop)() {
            break;
        }
        let filter = audit::filter(project, since);
        let (found, counts) = match audit::callers(&client.http, &client.token.borrow(), project, &filter) {
            Ok(found) => found,
            Err(e) => {
                let scope = format!("projects/{project}/vertex-ai-audit-log");
                match e.status {
                    Some(401) => {
                        return Err(GcpError {
                            message: format!(
                                "Vertex AI audit log read for project {project} was refused the credential: {}",
                                e.message
                            ),
                            status: Some(401),
                        }
                        .into());
                    }
                    Some(status) => {
                        reads.deny(&scope, if status == 403 { DENIED_PERMISSION } else { DENIED_UNREACHABLE });
                        let hint = match status {
                            403 => " Reading it needs roles/logging.privateLogViewer on the project.",
                            404 => " The project was not found; check the project ID.",
                            _ => "",
                        };
                        log::warn!(
                            "Vertex AI audit log not read for project {project} (HTTP {status}), so its AI-calling service \
                             accounts are unknown and its workloads are selected by catalog image only.{hint}"
                        );
                    }
                    None => {
                        reads.deny(&scope, DENIED_UNREACHABLE);
                        log::warn!(
                            "Vertex AI audit log not read for project {project} ({}); its workloads are selected by catalog \
                             image only.",
                            e.kind
                        );
                    }
                }
                continue;
            }
        };
        for caller in &found {
            models.entry(caller.email.to_lowercase()).or_default().extend(caller.models.iter().cloned());
        }
        let accounts: BTreeSet<&str> = found.iter().map(|c| c.email.as_str()).collect();
        log::info!(
            "Vertex AI audit log for {project}: {} model call(s) from {} service account(s) since {}{}",
            counts.calls,
            accounts.len(),
            isoformat_utc(since),
            if counts.capped { "; capped, older calls not read" } else { "" }
        );
    }
    Ok(models)
}

/// `accounts_shared`.
fn accounts_shared(found: &[Workload]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for w in found {
        let accounts: BTreeSet<String> = w.service_accounts.iter().map(|a| a.to_lowercase()).collect();
        for a in accounts {
            *counts.entry(a).or_default() += 1;
        }
    }
    counts
}

/// `record_for`.
fn record_for(selected: &Selected<'_>, callers: &BTreeMap<String, BTreeSet<String>>, sharing: &HashMap<String, usize>) -> Option<Record> {
    let workload = selected.workload;
    let Some(last_seen) = workload.last_seen else {
        log::warn!(
            "{}: neither an update nor a create time; skipped, because last_seen is required and inventing one would \
             date the record to the scan",
            workload.external_id
        );
        return None;
    };
    let classification = selected.findings.iter().map(|f| f.classification.as_str()).find(|c| !c.is_empty());
    let models: BTreeSet<&String> =
        selected.matched.iter().flat_map(|a| callers.get(&a.to_lowercase()).into_iter().flatten()).collect();
    let mut observations = Map::new();
    if let Some(c) = classification {
        observations.insert("classification".into(), json!(c));
    }
    if let Some(cluster) = &workload.cluster {
        observations.insert("host_group".into(), json!(cluster));
    }
    if !workload.images.is_empty() {
        observations.insert("install_path".into(), json!(workload.images.join(", ")));
    }
    observations.insert("occurrences".into(), json!([]));
    observations.insert("permissions".into(), json!([]));
    observations.insert("service_names".into(), json!([]));
    Some(Record::Agent(json!({
        "external_id": workload.external_id,
        "name": display_name(selected, sharing),
        "last_seen": pydantic_datetime(last_seen),
        "llm_models": models.iter().map(|m| json!({"name": m})).collect::<Vec<_>>(),
        "runs_on": "gcp",
        "creation_source": {
            "vendor": VENDOR,
            "address": {
                "instance": workload.project,
                "scope": workload.location,
                "resource_kind": workload.kind,
                "resource_id": workload.resource_id,
            },
            "observations": observations,
            "type": "CLOUD",
        },
    })))
}

/// `display_name`.
fn display_name(selected: &Selected<'_>, sharing: &HashMap<String, usize>) -> String {
    let workload = selected.workload;
    let mut name = workload.name.clone();
    if !selected.findings.is_empty() {
        let names: Vec<&str> = selected.findings.iter().map(|f| f.name.as_str()).collect();
        name.push_str(&format!(" [{}]", names.join(", ")));
    }
    if !workload.service_accounts.is_empty() {
        let shared =
            workload.service_accounts.iter().map(|a| sharing.get(&a.to_lowercase()).copied().unwrap_or(1)).max().unwrap_or(1);
        let accounts: Vec<String> = workload
            .service_accounts
            .iter()
            .map(|a| if workload.node_service_accounts.contains(a) { format!("{a}, node account") } else { a.clone() })
            .collect();
        let suffix = if shared > 1 { format!(", shared by {shared} workloads") } else { String::new() };
        name.push_str(&format!(" (runs as {}{suffix})", accounts.join(", ")));
    }
    name
}

/// `_log_summary`.
fn log_summary(found: &[Workload], selected: &[Selected<'_>], records: usize) {
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for w in found {
        *by_kind.entry(w.kind).or_default() += 1;
    }
    let mut by_reason: BTreeMap<&str, usize> = BTreeMap::new();
    for s in selected {
        for r in &s.reasons {
            *by_reason.entry(r).or_default() += 1;
        }
    }
    let join = |m: &BTreeMap<&str, usize>| {
        if m.is_empty() { "none".to_string() } else { m.iter().map(|(k, n)| format!("{k}: {n}")).collect::<Vec<_>>().join(", ") }
    };
    log::info!(
        "Cloud Run and GKE scan listed {} workload(s) ({}); {records} reported ({})",
        found.len(),
        join(&by_kind),
        join(&by_reason)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_cloud_run_ids() {
        assert!(is_region("us-central1"));
        assert!(is_region("europe-west4"));
        assert!(!is_region("US-central1"));
        assert!(!is_region("central1"));
        assert!(!is_region("us-central"));
        assert!(!is_region("us--1"));
    }
}
