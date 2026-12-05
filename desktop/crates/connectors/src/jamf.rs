//! Jamf Pro's side of a scan. Port of `discovery/endpoint/jamf/connector.py` and
//! `client.py`; their module docstrings are the spec.
//!
//! Each Mac's collector leaves its `arthur1.` payload in an Extension Attribute, which
//! `jamf recon` reports to Jamf Pro. This reads the computer inventory through Jamf's API
//! with an API client's credentials, a page at a time: by id when there is no lookback,
//! else keyset by report date then id, so a device reporting mid-scan is neither missed
//! nor read twice. Decoding and records are `endpoint::records`'.
//!
//! HTTP. A 401 drops the cached token and retries at once; a 429 or a 5xx waits
//! (`Retry-After`, capped at 30 seconds, or `retry.py`'s backoff), up to five attempts.
//! Calls go through `google_http::Http`, whose test hook the harness uses for the fake
//! Jamf too.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    time::{Duration as StdDuration, Instant},
};

use chrono::{Duration, Utc};
use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::Scan,
    py,
    scan::{self as run, Publisher, Record, ScanError},
};
use serde_json::Value;

use crate::{
    endpoint::{
        records::{Device, SourceType, records_for},
        scope::{DeviceGroup, DeviceScope, parse_group_names},
    },
    gce::backoff_seconds,
    google_http::{self, Http},
};

pub const VENDOR: &str = "jamf_pro";
const BASE_URL_FIELD: &str = "base_url";
const INCLUDE_GROUPS_FIELD: &str = "include_groups";
const EXCLUDE_GROUPS_FIELD: &str = "exclude_groups";
const CLIENT_ID_FIELD: &str = "client_id";
const CLIENT_SECRET_FIELD: &str = "client_secret";
pub const SENSITIVE_FIELDS: &[&str] = &[CLIENT_ID_FIELD, CLIENT_SECRET_FIELD];
const SECTIONS: [&str; 5] = ["GENERAL", "HARDWARE", "OPERATING_SYSTEM", "USER_AND_LOCATION", "EXTENSION_ATTRIBUTES"];
const GROUP_MEMBERSHIPS_SECTION: &str = "GROUP_MEMBERSHIPS";
const PAGE_SIZE: usize = 100;
const TOKEN_REFRESH_RATIO: f64 = 0.8;
const DARWIN_OS_NAMES: [&str; 3] = ["macos", "mac os x", "os x"];
const RETRY_STATUSES: [u16; 5] = [429, 500, 502, 503, 504];
const MAX_ATTEMPTS: u32 = 5;

fn jamf_error(message: String, status: Option<u16>) -> ScanError {
    ScanError::Vendor { kind: "JamfError", message, status, code: None }
}

struct Settings {
    base_url: String,
    client_id: String,
    client_secret: String,
    include_groups: Vec<String>,
    exclude_groups: Vec<String>,
}

impl Settings {
    fn scoped_to_groups(&self) -> bool {
        !self.include_groups.is_empty() || !self.exclude_groups.is_empty()
    }
}

/// `address_problem`: what `requests` and `urlsplit` would refuse in the address.
fn address_problem(url: &str) -> Option<&'static str> {
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Some("must not contain a username or password");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => (h, Some(p)),
        _ => (authority, None),
    };
    let bad_port = port.is_some_and(|p| !p.is_empty() && (p.parse::<u32>().map_or(true, |n| n > 65535)));
    if host.is_empty() || bad_port || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("is not a valid address: its host or port cannot be parsed");
    }
    None
}

/// `_settings_from`.
fn settings_from(credentials: &BTreeMap<String, String>, fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let base_url = py::strip(fields.get(BASE_URL_FIELD).map(String::as_str).unwrap_or_default()).to_string();
    let mut missing: Vec<&str> =
        [CLIENT_ID_FIELD, CLIENT_SECRET_FIELD].into_iter().filter(|k| credentials.get(*k).is_none_or(|v| v.is_empty())).collect();
    if base_url.is_empty() {
        missing.insert(0, BASE_URL_FIELD);
    }
    if !missing.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Jamf source is missing required field(s): {}. {BASE_URL_FIELD} is a source field; {CLIENT_ID_FIELD} and \
             {CLIENT_SECRET_FIELD} are secrets.",
            missing.join(", ")
        )));
    }
    if !base_url.to_lowercase().starts_with("https://") {
        let scheme = base_url.split("://").next().filter(|s| !s.is_empty()).unwrap_or(&base_url);
        return Err(ScanError::Configuration(format!(
            "Jamf base_url must be https, got {}. The token request carries client_secret in its body.",
            py::repr(scheme)
        )));
    }
    if let Some(problem) = address_problem(&base_url) {
        return Err(ScanError::Configuration(format!("Jamf base_url {problem}.")));
    }
    Ok(Settings {
        base_url,
        client_id: credentials[CLIENT_ID_FIELD].clone(),
        client_secret: credentials[CLIENT_SECRET_FIELD].clone(),
        include_groups: parse_group_names(fields.get(INCLUDE_GROUPS_FIELD).map(String::as_str)),
        exclude_groups: parse_group_names(fields.get(EXCLUDE_GROUPS_FIELD).map(String::as_str)),
    })
}

/// `JamfClient`.
struct Client<'s> {
    settings: &'s Settings,
    http: Http,
    token: RefCell<Option<(String, Instant)>>,
    sections: Vec<&'static str>,
}

impl Client<'_> {
    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.settings.base_url.trim_end_matches('/'), path.trim_start_matches('/'))
    }

    /// `_bearer`: the cached token, or a new one from the client credentials.
    fn bearer(&self) -> Result<String, ScanError> {
        if let Some((token, expires)) = self.token.borrow().as_ref()
            && Instant::now() < *expires
        {
            return Ok(token.clone());
        }
        let form = [
            ("grant_type", "client_credentials"),
            ("client_id", self.settings.client_id.as_str()),
            ("client_secret", self.settings.client_secret.as_str()),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", google_http::encode(v)))
        .collect::<Vec<_>>()
        .join("&");
        let response = self
            .http
            .post(&self.url("/api/oauth/token"), "application/x-www-form-urlencoded", &form, &[])
            .map_err(|e| jamf_error(format!("Jamf token request unreachable: {e}"), None))?;
        if response.status != 200 {
            return Err(jamf_error(format!("Jamf token request failed with HTTP {}", response.status), Some(response.status)));
        }
        let payload: Value = serde_json::from_str(&response.body).map_err(|e| ScanError::other("JSONDecodeError", e.to_string()))?;
        let token = match &payload["access_token"] {
            Value::String(s) if !s.is_empty() => s.clone(),
            _ => return Err(jamf_error("Jamf token response carried no access_token".into(), None)),
        };
        let expires_in = payload["expires_in"].as_f64().unwrap_or(0.0);
        let expires = Instant::now() + StdDuration::from_secs_f64((expires_in * TOKEN_REFRESH_RATIO).max(0.0));
        *self.token.borrow_mut() = Some((token.clone(), expires));
        Ok(token)
    }

    /// `_get`, with `requests`' encoding of the parameters (a list repeats its key).
    fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value, ScanError> {
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", google_http::encode(v))).collect();
        let url = if query.is_empty() { self.url(path) } else { format!("{}?{}", self.url(path), query.join("&")) };
        let mut last = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            let auth = format!("Bearer {}", self.bearer()?);
            let response = match self.http.get(&url, &[("Authorization", auth.as_str()), ("Accept", "application/json")]) {
                Ok(r) => r,
                Err(e) => {
                    if attempt == MAX_ATTEMPTS {
                        return Err(jamf_error(format!("Jamf GET {path} unreachable: {e}"), None));
                    }
                    last = "ConnectionError".into();
                    std::thread::sleep(StdDuration::from_secs_f64(backoff_seconds(attempt, None)));
                    continue;
                }
            };
            if response.status == 200 {
                return serde_json::from_str(&response.body).map_err(|e| ScanError::other("JSONDecodeError", e.to_string()));
            }
            if response.status == 401 && attempt < MAX_ATTEMPTS {
                *self.token.borrow_mut() = None;
                last = "HTTP 401".into();
                continue;
            }
            if RETRY_STATUSES.contains(&response.status) && attempt < MAX_ATTEMPTS {
                std::thread::sleep(StdDuration::from_secs_f64(backoff_seconds(attempt, response.retry_after.as_deref())));
                last = format!("HTTP {}", response.status);
                continue;
            }
            return Err(jamf_error(format!("Jamf GET {path} failed with HTTP {}", response.status), Some(response.status)));
        }
        Err(jamf_error(format!("Jamf GET {path} still failing after {MAX_ATTEMPTS} attempts ({last})"), None))
    }

    /// `computer_groups`: the groups a scope's names resolve against.
    fn computer_groups(&self) -> Result<Vec<DeviceGroup>, ScanError> {
        let body = self.get("/api/v1/computer-groups", &[]).map_err(|e| match e {
            ScanError::Vendor { kind, message, status: Some(403), code } => ScanError::Vendor {
                kind,
                message: format!(
                    "{message}. Scoping a Jamf source to device groups needs the API client's role to hold Read Smart \
                     Computer Groups and Read Static Computer Groups."
                ),
                status: Some(403),
                code,
            },
            other => other,
        })?;
        let Value::Array(groups) = body else {
            return Err(jamf_error("Jamf GET /api/v1/computer-groups did not return a list".into(), None));
        };
        Ok(groups
            .iter()
            .filter(|g| !g["id"].is_null() && !g["name"].is_null())
            .map(|g| DeviceGroup { id: google_http::py_str(&g["id"]), name: google_http::py_str(&g["name"]) })
            .collect())
    }

    /// One page of the inventory: `_enumerate_by_id` when `since` is None, else
    /// `_keyset_by_report_date`. `after` is the last page's (report date, id).
    fn page(&self, since: Option<&str>, after: Option<&(String, String)>) -> Result<Vec<Value>, ScanError> {
        let mut params: Vec<(&str, String)> = self.sections.iter().map(|s| ("section", s.to_string())).collect();
        params.push(("page", "0".into()));
        params.push(("page-size", PAGE_SIZE.to_string()));
        match since {
            None => {
                params.push(("sort", "id:asc".into()));
                if let Some((_, id)) = after {
                    params.push(("filter", format!("id=gt={id}")));
                }
            }
            Some(since) => {
                params.push(("sort", "general.reportDate:asc,id:asc".into()));
                params.push((
                    "filter",
                    match after {
                        None => format!("general.reportDate=gt=\"{since}\""),
                        Some((date, id)) => {
                            format!("general.reportDate=gt=\"{date}\",(general.reportDate==\"{date}\";id=gt={id})")
                        }
                    },
                ));
            }
        }
        let body = self.get("/api/v1/computers-inventory", &params)?;
        Ok(body["results"].as_array().cloned().unwrap_or_default())
    }
}

/// `str(value)` where the value is set; None for null or absent.
fn opt(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| google_http::py_str(v))
}

/// `value or None`.
fn or_none(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::Bool(false) => None,
        other => Some(google_http::py_str(other)),
    }
}

/// `_to_device`.
fn to_device(record: &Value) -> Device {
    let general = &record["general"];
    let os = &record["operatingSystem"];
    let user = &record["userAndLocation"];
    let hardware = &record["hardware"];
    let mut attributes: Vec<(String, Option<String>)> = Vec::new();
    for section in [record, general, os, user, hardware] {
        for attribute in section["extensionAttributes"].as_array().into_iter().flatten() {
            let Some(name) = or_none(&attribute["name"]) else { continue };
            let value = attribute["values"].as_array().and_then(|v| v.first()).map(google_http::py_str);
            match attributes.iter_mut().find(|(k, _)| *k == name) {
                Some(slot) => slot.1 = value,
                None => attributes.push((name, value)),
            }
        }
    }
    let platform = match &os["name"] {
        Value::String(name) if DARWIN_OS_NAMES.contains(&py::strip(name).to_lowercase().as_str()) => Some("darwin".to_string()),
        _ => None,
    };
    Device {
        device_key: or_none(&general["managementId"]).or_else(|| or_none(&record["id"])).unwrap_or_default(),
        last_reported: opt(&general["reportDate"]),
        name: opt(&general["name"]),
        group: or_none(&user["department"]).or_else(|| or_none(&user["building"])),
        os_version: opt(&os["version"]),
        platform,
        assigned_user: opt(&user["username"]),
        group_ids: record["groupMemberships"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| !m["groupId"].is_null())
            .map(|m| google_http::py_str(&m["groupId"]))
            .collect(),
        attributes,
        runs_on: "endpoint",
        address_scope: None,
    }
}

/// Run one (source, config) of vendor `jamf_pro` to its outcome. Blocking.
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

/// `JamfConnector.scan`.
fn scan(publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let settings = settings_from(&scan.credentials, &scan.source_fields)?;
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;
    let mut sections = SECTIONS.to_vec();
    if settings.scoped_to_groups() {
        sections.push(GROUP_MEMBERSHIPS_SECTION);
    }
    let client = Client { settings: &settings, http: Http::new(), token: RefCell::new(None), sections };
    let scope = if settings.scoped_to_groups() {
        DeviceScope::resolve(&settings.include_groups, &settings.exclude_groups, &client.computer_groups()?)?
    } else {
        DeviceScope::everything()
    };
    publisher.set_device_coverage(scope.new_coverage());
    log::info!(
        "Jamf scan starting against {}, catalog {}, {} agent(s), lookback {}h, scope: {}",
        settings.base_url,
        matcher.catalog_sha(),
        matcher.agent_count(),
        scan.lookback_hours,
        scope.describe()
    );
    let since = (scan.lookback_hours > 0)
        .then(|| (Utc::now() - Duration::hours(scan.lookback_hours)).format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let mut after: Option<(String, String)> = None;
    let mut stopped_early = false;
    'pages: loop {
        let results = client.page(since.as_deref(), after.as_ref())?;
        if results.is_empty() {
            break;
        }
        for record in &results {
            let device = to_device(record);
            read_device(publisher, &scope, &matcher, &device)?;
            if publisher.should_stop() {
                stopped_early = true;
                break 'pages;
            }
        }
        let tail = results.last().expect("not empty");
        let tail_id = opt(&tail["id"]);
        match &since {
            None => match tail_id {
                Some(id) => after = Some((String::new(), id)),
                None => {
                    log::warn!("Jamf returned a record with no id; ending the roster walk rather than repeating the same filter");
                    break;
                }
            },
            Some(_) => match (or_none(&tail["general"]["reportDate"]), tail_id) {
                (Some(date), Some(id)) => after = Some((date, id)),
                _ => {
                    log::warn!(
                        "Jamf returned a record with no reportDate or id; ending this page walk rather than repeating \
                         the same filter"
                    );
                    break;
                }
            },
        }
    }
    let coverage = publisher.device_coverage_mut().cloned().unwrap_or_default();
    if stopped_early {
        log::info!("Jamf scan stopped early on request after {} device(s)", coverage.devices_read);
    }
    log::info!(
        "Jamf scan read {} device(s): {} decoded, {} unreadable",
        coverage.devices_read,
        coverage.devices_decoded,
        coverage.devices_unreadable
    );
    if coverage.devices_in_scope > 0 && coverage.devices_decoded == 0 {
        log::warn!(
            "Jamf scan decoded 0 of {} device(s). This reads as a clean fleet and is almost never one: the collector \
             may not be installed, its Extension Attribute may not be scoped to these devices, or no Mac has run `jamf \
             recon` since it was deployed.",
            coverage.devices_in_scope
        );
    }
    Ok(())
}

fn read_device(publisher: &mut Publisher<'_>, scope: &DeviceScope, matcher: &Matcher, device: &Device) -> Result<(), ScanError> {
    let Some(coverage) = publisher.device_coverage_mut() else { return Ok(()) };
    if !scope.admit(device, coverage) {
        return Ok(());
    }
    let read = records_for(device, matcher, VENDOR, SourceType::Endpoint).map_err(|e| ScanError::other("ValidationError", e.0))?;
    if let Some(why) = read.unreadable {
        coverage.count_unreadable(why, Some(device.unreadable(why)));
        return Ok(());
    }
    coverage.devices_decoded += 1;
    if !read.records.is_empty() {
        publisher.publish(read.records.into_iter().map(Record::Agent).collect())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_checked_as_the_engine_checks_them() {
        let creds = BTreeMap::from([(CLIENT_ID_FIELD.to_string(), "id".to_string())]);
        let fields = BTreeMap::new();
        assert_eq!(
            settings_from(&creds, &fields).err().unwrap().message(),
            "Jamf source is missing required field(s): base_url, client_secret. base_url is a source field; client_id \
             and client_secret are secrets."
        );
        let creds = BTreeMap::from([(CLIENT_ID_FIELD.to_string(), "id".into()), (CLIENT_SECRET_FIELD.to_string(), "s".into())]);
        let http = BTreeMap::from([(BASE_URL_FIELD.to_string(), "http://jamf.example.com".to_string())]);
        assert_eq!(
            settings_from(&creds, &http).err().unwrap().message(),
            "Jamf base_url must be https, got 'http'. The token request carries client_secret in its body."
        );
        let userinfo = BTreeMap::from([(BASE_URL_FIELD.to_string(), "https://u:p@jamf.example.com".to_string())]);
        assert_eq!(settings_from(&creds, &userinfo).err().unwrap().message(), "Jamf base_url must not contain a username or password.");
    }
}
