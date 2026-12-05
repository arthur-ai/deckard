//! Google Cloud's side of a network scan (vendor `gcp_network`). Port of
//! `discovery/network/gcp_logging/{client,connector,records}.py`; their docstrings are
//! the spec.
//!
//! Reads one project's Cloud DNS query logs and its serverless VPC flow logs over the
//! lookback (a day when none is set), through Cloud Logging's `entries:list`. A VM's DNS
//! lookup of an inference host makes that VM a record; a Cloud Run job's or service's
//! flow to an address DNS resolved for an inference host (and for nothing else) makes it
//! one. A job execution is folded into its job by the project's job list, when it can be
//! read.
//!
//! WHAT GOOGLE ANSWERED. A refused read is `LoggingReadError`, `Google answered {status}:
//! {message}`, retried on 429 and 5xx; a 401 first refreshes the token and resends, twice
//! at most, as google-auth's `AuthorizedSession` does.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Duration, FixedOffset, Utc};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::python_isoformat,
};

use crate::{
    gcp_credentials::{self, Credentials, Token},
    google_http::{self, Http},
    network::{
        self,
        hosts::{DestinationMatcher, InferenceDestination},
        named,
        records::{NetworkRecord, latest, network_record},
    },
};

pub const VENDOR: &str = "gcp_network";
pub const SENSITIVE_FIELDS: &[&str] = &[gcp_credentials::SERVICE_ACCOUNT_KEY_FIELD];
const PROJECT_ID_FIELD: &str = "project_id";
pub const ALLOW_ADC_ENV_VAR: &str = "ARTHUR_ENGINE_GCP_NETWORK_ALLOW_ADC";
const ENTRIES_LIST_URL: &str = "https://logging.googleapis.com/v2/entries:list";
const PAGE_SIZE: u32 = 1000;
const MAX_ATTEMPTS: u32 = 5;
const MAX_RETRY_WAIT: f64 = 60.0;
const MAX_ENTRIES: usize = 200_000;
const BATCH_SIZE: usize = 100;
const MAX_DESTINATIONS: usize = 50;
const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];

/// An authorized session: the token, refreshed on a 401.
struct Session {
    http: Http,
    credentials: Credentials,
    /// The access token and its quota project.
    token: Option<(String, Option<String>)>,
}

fn read_error(status: Option<u16>, message: &str) -> ScanError {
    let text = match status {
        Some(s) => format!("Google answered {s}: {message}"),
        None => format!("Google could not be reached: {message}"),
    };
    ScanError::Vendor { kind: "LoggingReadError", message: text, status, code: None }
}

impl Session {
    fn token(&mut self, refresh: bool) -> Result<(String, Option<String>), ScanError> {
        if refresh || self.token.is_none() {
            // google-auth's RefreshError carries no status: a provider error here.
            let token = self.credentials.token(&self.http).map_err(|e| match e {
                ScanError::Vendor { kind, message, code, .. } => ScanError::Vendor { kind, message, status: None, code },
                other => other,
            })?;
            let token: Token = token;
            self.token = Some((token.access_token, token.quota_project));
        }
        Ok(self.token.clone().expect("set above"))
    }

    fn once(&mut self, post: Option<&Value>, url: &str, refresh: bool) -> Result<Result<google_http::Response, String>, ScanError> {
        let (access_token, quota_project) = self.token(refresh)?;
        let auth = format!("Bearer {access_token}");
        let mut headers = vec![("Authorization", auth.as_str())];
        if let Some(project) = &quota_project {
            headers.push(("x-goog-user-project", project.as_str()));
        }
        Ok(match post {
            Some(body) => self.http.post(url, "application/json", &body.to_string(), &headers),
            None => self.http.get(url, &headers),
        })
    }

    /// `AuthorizedSession.request`: a 401 refreshes the token and resends, twice at most.
    fn authorized(&mut self, post: Option<&Value>, url: &str) -> Result<Result<google_http::Response, String>, ScanError> {
        let mut response = self.once(post, url, false)?;
        for _ in 0..2 {
            match &response {
                Ok(r) if r.status == 401 => response = self.once(post, url, true)?,
                _ => break,
            }
        }
        Ok(response)
    }

    /// `_send`.
    fn send(&mut self, post: Option<&Value>, url: &str) -> Result<Value, ScanError> {
        for attempt in 0..MAX_ATTEMPTS {
            let last = attempt == MAX_ATTEMPTS - 1;
            let response = match self.authorized(post, url)? {
                Ok(r) => r,
                Err(e) => {
                    if last {
                        return Err(read_error(None, &e));
                    }
                    std::thread::sleep(backoff(attempt, None));
                    continue;
                }
            };
            if response.status < 400 {
                return serde_json::from_str(&response.body)
                    .map_err(|e| ScanError::other("JSONDecodeError", e.to_string()));
            }
            if !RETRY_STATUSES.contains(&response.status) || last {
                let message = serde_json::from_str::<Value>(&response.body)
                    .ok()
                    .and_then(|v| v.get("error")?.get("message").filter(|m| !m.is_null()).map(google_http::py_str))
                    .filter(|m| !m.is_empty())
                    .unwrap_or(response.reason.clone());
                return Err(read_error(Some(response.status), &message));
            }
            std::thread::sleep(backoff(attempt, None));
        }
        unreachable!("the last attempt returns")
    }
}

/// `_backoff`.
fn backoff(attempt: u32, retry_after: Option<&str>) -> std::time::Duration {
    if let Some(r) = retry_after.map(str::trim).filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())) {
        return std::time::Duration::from_secs_f64(r.parse::<f64>().unwrap_or(0.0).min(MAX_RETRY_WAIT));
    }
    std::time::Duration::from_secs_f64((2f64.powi(attempt as i32) + rand::random::<f64>()).min(MAX_RETRY_WAIT))
}

fn dns_filter(project: &str, since: &str) -> String {
    format!(
        "logName=\"projects/{project}/logs/dns.googleapis.com%2Fdns_queries\" AND jsonPayload.responseCode=\"NOERROR\" AND timestamp>=\"{since}\""
    )
}

fn serverless_flow_filter(project: &str, since: &str) -> String {
    format!(
        "logName=\"projects/{project}/logs/compute.googleapis.com%2Fvpc_flows\" AND jsonPayload.src_serverless_details:* AND timestamp>=\"{since}\""
    )
}

/// `_read` over `read_entries`: true if it stopped at the cap.
fn read(session: &mut Session, project: &str, filter: &str, mut each: impl FnMut(&Value, &mut Session)) -> Result<bool, ScanError> {
    let mut body = json!({
        "resourceNames": [format!("projects/{project}")],
        "filter": filter,
        "orderBy": "timestamp asc",
        "pageSize": PAGE_SIZE,
    });
    let mut count = 0usize;
    loop {
        let page = session.send(Some(&body), ENTRIES_LIST_URL)?;
        for entry in page.get("entries").and_then(Value::as_array).into_iter().flatten() {
            if count >= MAX_ENTRIES {
                return Ok(true);
            }
            count += 1;
            each(entry, session);
        }
        match page.get("nextPageToken").filter(|t| !t.is_null() && t.as_str() != Some("")) {
            Some(token) => body["pageToken"] = token.clone(),
            None => return Ok(false),
        }
    }
}

/// `list_run_jobs`.
fn list_run_jobs(session: &mut Session, project: &str, region: &str) -> Result<HashSet<String>, ScanError> {
    let base = format!("https://run.googleapis.com/v2/projects/{project}/locations/{region}/jobs?pageSize=500");
    let mut names = HashSet::new();
    let mut url = base.clone();
    loop {
        let page = session.send(None, &url)?;
        for job in page.get("jobs").and_then(Value::as_array).into_iter().flatten() {
            let name = job.get("name").map(google_http::py_str).unwrap_or_default();
            names.insert(name.rsplit('/').next().unwrap_or_default().to_string());
        }
        match page.get("nextPageToken").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            Some(token) => url = format!("{base}&pageToken={}", google_http::encode(token)),
            None => return Ok(names),
        }
    }
}

struct Workload {
    project: String,
    location: String,
    kind: &'static str,
    identity: String,
    label: String,
    network: String,
    destinations: BTreeMap<String, InferenceDestination>,
    last_seen: Option<DateTime<FixedOffset>>,
}

impl Workload {
    fn saw(&mut self, destination: &InferenceDestination, host: &str, when: DateTime<FixedOffset>) {
        self.destinations.entry(host.to_string()).or_insert_with(|| destination.clone());
        self.last_seen = Some(latest(self.last_seen, when));
    }
}

#[derive(Default)]
struct Counts {
    lookups: usize,
    inference_lookups: usize,
    unplaced_lookups: usize,
    flows: usize,
    inference_flows: usize,
    ambiguous_flows: usize,
}

/// `NetworkFold`.
struct Fold {
    matcher: DestinationMatcher,
    project: String,
    run_jobs: HashMap<String, HashSet<String>>,
    workloads: IndexMap<(&'static str, String, String, String), Workload>,
    inference_ips: HashMap<String, (String, InferenceDestination)>,
    other_ips: HashSet<String>,
    counts: Counts,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `_timestamp`: RFC 3339, `Z` read as UTC, fractions cut to microseconds.
fn timestamp(raw: Option<&str>) -> Option<DateTime<FixedOffset>> {
    let raw = raw.filter(|r| !r.is_empty())?.replace('Z', "+00:00");
    let raw = Regex::new(r"(\.\d{6})\d+").unwrap().replace(&raw, "$1");
    let (naive, offset) = network::fromisoformat(&raw)?;
    match offset {
        Some(o) => o.from_local_datetime(&naive).single(),
        // A naive time cannot be compared with the aware ones; the engine would fail
        // on it, so it is dropped here.
        None => None,
    }
}

use chrono::TimeZone;

/// `_answer_addresses`.
fn answer_addresses(rdata: &str) -> BTreeSet<String> {
    rdata
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 5 || !matches!(parts[3].to_lowercase().as_str(), "a" | "aaaa") {
                return None;
            }
            network::hosts::ip_address(parts[4]).map(|ip| ip.to_string())
        })
        .collect()
}

impl Fold {
    fn lookup(&mut self, entry: &Value) {
        let empty = json!({});
        let payload = entry.get("jsonPayload").filter(|p| p.is_object()).unwrap_or(&empty);
        let when = timestamp(entry.get("timestamp").and_then(Value::as_str));
        let name = deckard_core::py::strip(text(payload, "queryName")).to_lowercase().trim_end_matches('.').to_string();
        let Some(when) = when.filter(|_| !name.is_empty()) else { return };
        self.counts.lookups += 1;
        let destination = self.matcher.matches(&name).cloned();
        let answers = answer_addresses(text(payload, "rdata"));
        let Some(destination) = destination else {
            self.other_ips.extend(answers);
            return;
        };
        self.counts.inference_lookups += 1;
        for ip in answers {
            let known = self.inference_ips.entry(ip.clone()).or_insert_with(|| (name.clone(), destination.clone()));
            if known.0 != name {
                self.other_ips.insert(ip);
            }
        }
        let vm_id = deckard_core::py::strip(text(payload, "vmInstanceIdString")).to_string();
        let project = deckard_core::py::strip(text(payload, "vmProjectId")).to_string();
        let zone = deckard_core::py::strip(text(payload, "vmZoneName")).to_string();
        if vm_id.is_empty() || project.is_empty() || zone.is_empty() {
            self.counts.unplaced_lookups += 1;
            return;
        }
        let instance_name = text(payload, "vmInstanceName");
        let label = Regex::new(r"^\d+\.")
            .unwrap()
            .replace(if instance_name.is_empty() { &vm_id } else { instance_name }, "")
            .into_owned();
        let workload = self.workloads.entry(("vm", project.clone(), zone.clone(), vm_id.clone())).or_insert_with(|| Workload {
            project,
            location: zone,
            kind: "instance",
            identity: vm_id,
            label,
            network: String::new(),
            destinations: BTreeMap::new(),
            last_seen: None,
        });
        if workload.network.is_empty() {
            workload.network = text(payload, "sourceNetwork").to_string();
        }
        workload.saw(&destination, &name, when);
    }

    fn flow(&mut self, entry: &Value, session: &mut Session) {
        let empty = json!({});
        let payload = entry.get("jsonPayload").filter(|p| p.is_object()).unwrap_or(&empty);
        let raw_time = Some(text(entry, "timestamp")).filter(|t| !t.is_empty()).or(Some(text(payload, "start_time")));
        let when = timestamp(raw_time);
        let serverless = payload.get("src_serverless_details").filter(|s| s.as_object().is_some_and(|o| !o.is_empty()));
        let dest_ip = deckard_core::py::strip(text(payload.get("connection").unwrap_or(&empty), "dest_ip")).to_string();
        let (Some(serverless), Some(when)) = (serverless, when) else { return };
        if dest_ip.is_empty() {
            return;
        }
        self.counts.flows += 1;
        let Some(known) = self.inference_ips.get(&dest_ip).cloned() else { return };
        if self.other_ips.contains(&dest_ip) {
            self.counts.ambiguous_flows += 1;
            return;
        }
        let region = text(serverless, "region").to_string();
        let Some(identity) = self.serverless_identity(serverless, &region, session) else { return };
        self.counts.inference_flows += 1;
        let project = text(serverless, "project_id").to_string();
        let label = identity.rsplit('/').next().unwrap_or_default().to_string();
        let workload = self
            .workloads
            .entry(("run", project.clone(), region.clone(), identity.clone()))
            .or_insert_with(|| Workload {
                project,
                location: region,
                kind: "workload",
                identity,
                label,
                network: String::new(),
                destinations: BTreeMap::new(),
                last_seen: None,
            });
        if workload.network.is_empty() {
            workload.network = text(payload.get("src_vpc").unwrap_or(&empty), "vpc_name").to_string();
        }
        workload.saw(&known.1, &known.0, when);
    }

    fn serverless_identity(&mut self, details: &Value, region: &str, session: &mut Session) -> Option<String> {
        let empty = json!({});
        let job = text(details.get("cloud_run_job_details").unwrap_or(&empty), "job_name");
        if !job.is_empty() {
            return Some(format!("run/jobs/{}", self.job_of(job, region, session)));
        }
        let service = text(details.get("cloud_run_service_details").unwrap_or(&empty), "service_name");
        (!service.is_empty()).then(|| format!("run/services/{service}"))
    }

    fn job_of(&mut self, execution: &str, region: &str, session: &mut Session) -> String {
        if !self.run_jobs.contains_key(region) {
            let jobs = if region.is_empty() {
                HashSet::new()
            } else {
                list_run_jobs(session, &self.project, region).unwrap_or_else(|e| {
                    log::warn!(
                        "GCP network logs: Cloud Run jobs in {region} not listed ({}); job executions there are reported by execution name.",
                        e.message()
                    );
                    HashSet::new()
                })
            };
            self.run_jobs.insert(region.to_string(), jobs);
        }
        self.run_jobs[region]
            .iter()
            .filter(|j| execution.starts_with(&format!("{j}-")) || execution == j.as_str())
            .max_by_key(|j| j.len())
            .cloned()
            .unwrap_or_else(|| execution.to_string())
    }

    fn records(&self) -> Vec<Record> {
        self.workloads
            .values()
            .filter(|w| !w.destinations.is_empty())
            .map(|w| {
                let providers: Vec<String> = w
                    .destinations
                    .values()
                    .map(|d| d.provider.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                let scope = format!("{}/{}", w.project, w.location);
                network_record(NetworkRecord {
                    external_id: format!("{scope}/{}/{}", w.kind, w.identity),
                    name: format!("{} calling {}", w.label, named(&providers)),
                    last_seen: w.last_seen.expect("a workload is made by a call"),
                    runs_on: "gcp",
                    vendor: VENDOR,
                    instance: &w.identity,
                    scope: &scope,
                    kind: w.kind,
                    resource_id: &w.identity,
                    host_name: &w.label,
                    host_group: &w.network,
                    destinations: w
                        .destinations
                        .iter()
                        .take(MAX_DESTINATIONS)
                        .map(|(host, d)| json!({"host": host, "provider": d.provider}))
                        .collect(),
                })
            })
            .collect()
    }
}

/// Run one (source, config) of vendor `gcp_network` to its outcome. Blocking.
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

fn scan(publisher: &mut Publisher<'_>, now: DateTime<Utc>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let project = deckard_core::py::strip(scan.source_fields.get(PROJECT_ID_FIELD).map(String::as_str).unwrap_or_default())
        .to_string();
    if project.is_empty() {
        return Err(ScanError::Configuration(format!(
            "GCP network logs source is missing required field '{PROJECT_ID_FIELD}': the project whose Cloud DNS and flow logs are read (the host project under Shared VPC)."
        )));
    }
    let extra = network::extra_destinations_from(&scan.source_fields)?;
    let configured =
        gcp_credentials::service_account_credentials(&scan.credentials, "GCP network logs source", ALLOW_ADC_ENV_VAR)?;
    let since = now - if scan.lookback_hours > 0 { Duration::hours(scan.lookback_hours) } else { Duration::days(1) };
    let http = Http::new();
    let credentials = match configured {
        Some(c) => c,
        None => gcp_credentials::application_default(&http)?,
    };
    let mut session = Session { http, credentials, token: None };
    let since_text = python_isoformat(since.fixed_offset());
    log::info!("GCP network logs scan starting against project {project} since {since_text}");
    let mut fold = Fold {
        matcher: DestinationMatcher::new(&extra),
        project: project.clone(),
        run_jobs: HashMap::new(),
        workloads: IndexMap::new(),
        inference_ips: HashMap::new(),
        other_ips: HashSet::new(),
        counts: Counts::default(),
    };
    let mut capped = read(&mut session, &project, &dns_filter(&project, &since_text), |e, _| fold.lookup(e))?;
    capped |= read(&mut session, &project, &serverless_flow_filter(&project, &since_text), |e, s| fold.flow(e, s))?;
    let records = fold.records();
    let c = &fold.counts;
    log::info!(
        "GCP network logs for {project}: {} DNS lookup(s), {} to inference hosts ({} from sources DNS does not name); {} serverless flow(s), {} to inference addresses, {} to addresses shared with other hosts and skipped; {} record(s)",
        c.lookups,
        c.inference_lookups,
        c.unplaced_lookups,
        c.flows,
        c.inference_flows,
        c.ambiguous_flows,
        records.len()
    );
    if capped {
        log::warn!("GCP network logs for {project}: stopped at {MAX_ENTRIES} entries in a log; shorten the lookback to read the rest");
    }
    for chunk in records.chunks(BATCH_SIZE) {
        publisher.publish(chunk.to_vec())?;
    }
    Ok(())
}
