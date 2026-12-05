//! A cluster's Kubernetes API, read-only, and what the container connectors read off its
//! objects. Shared by `aws_containers` (EKS) and `gcp_containers` (GKE): the engine's two
//! `client.py`s and `workloads.py`s carry the same code twice, which this ports once,
//! with the two differences (how a refusal is worded and retried) as parameters.
//!
//! THE CLUSTER'S ENDPOINT IS TRUSTED ONLY AGAINST THE CA ITS CLOUD RETURNED, as
//! `requests.get(verify=ca_path)` trusts it: no system root is added.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use chrono::{DateTime, FixedOffset};
use deckard_classify::document::{py_str, truthy};
use serde_json::{Map, Value};

/// `discovery.retry`.
pub const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];
pub const MAX_ATTEMPTS: u32 = 5;
const BACKOFF_BASE_SECONDS: f64 = 1.0;
const BACKOFF_CAP_SECONDS: f64 = 30.0;
pub const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 1000;
const TIMEOUT: Duration = Duration::from_secs(30);

/// `backoff_seconds`.
pub fn backoff(attempt: u32, retry_after: Option<&str>) -> Duration {
    if let Some(seconds) = retry_after.and_then(|r| r.trim().parse::<f64>().ok()) {
        return Duration::from_secs_f64(seconds.clamp(0.0, BACKOFF_CAP_SECONDS));
    }
    let window = (BACKOFF_BASE_SECONDS * 2f64.powi(attempt as i32 - 1)).min(BACKOFF_CAP_SECONDS);
    Duration::from_secs_f64(rand::random::<f64>() * window)
}

/// A Kubernetes call that failed: `KubernetesError` (EKS) or `GcpContainersError` (GKE).
#[derive(Debug, Clone)]
pub struct KubeError {
    pub message: String,
    pub status: Option<u16>,
}

/// Why a read ended without an answer.
pub enum Failure {
    Error(KubeError),
    /// The scan's stop check fired: `ScanStopped`.
    Stopped,
}

impl From<KubeError> for Failure {
    fn from(e: KubeError) -> Self {
        Failure::Error(e)
    }
}

/// How each cloud's client words and retries a failed call.
#[derive(Clone, Copy)]
pub enum Flavour {
    /// `aws_containers.client`: Kubernetes' `Status` message; retried on RETRY_STATUSES.
    Eks,
    /// `gcp_containers.client`: Google's `error` or Kubernetes' `Status`; a 403 that is a
    /// rate limit is retried too, and reported as 429.
    Gke,
}

const RATE_LIMIT_REASONS: &[&str] = &["rateLimitExceeded", "userRateLimitExceeded", "RATE_LIMIT_EXCEEDED"];

/// `_error`: Google's `error` object, or Kubernetes' `Status`.
fn error_object(body: &str, flavour: Flavour) -> Map<String, Value> {
    let Ok(Value::Object(body)) = serde_json::from_str::<Value>(body) else { return Map::new() };
    if let Flavour::Gke = flavour
        && let Some(Value::Object(error)) = body.get("error")
    {
        return error.clone();
    }
    if body.get("kind").and_then(Value::as_str) == Some("Status") { body } else { Map::new() }
}

/// `_message`: `: <the reason>`, or nothing.
pub fn message(body: &str, flavour: Flavour) -> String {
    let error = error_object(body, flavour);
    let message = error.get("message").filter(|m| truthy(m)).map(py_str).unwrap_or_default();
    let message = message.trim();
    if message.is_empty() { String::new() } else { format!(": {}", message.chars().take(300).collect::<String>()) }
}

/// `_is_rate_limit`.
pub fn is_rate_limit(body: &str) -> bool {
    let error = error_object(body, Flavour::Gke);
    let mut reasons = vec![error.get("reason").map(py_str).unwrap_or_else(|| "None".into())];
    for key in ["errors", "details"] {
        if let Some(Value::Array(entries)) = error.get(key) {
            reasons.extend(entries.iter().filter(|e| e.is_object()).map(|e| e.get("reason").map(py_str).unwrap_or_else(|| "None".into())));
        }
    }
    reasons.iter().any(|r| RATE_LIMIT_REASONS.contains(&r.as_str()))
}

/// The URL without its host: what a log line names the call by.
pub fn path_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    format!("/{}", rest.split_once('/').map_or(rest, |(_, p)| p))
}

/// One cluster's Kubernetes API.
pub struct Kube {
    agent: ureq::Agent,
    base: String,
    flavour: Flavour,
    /// `limit` per page: the client's PAGE_SIZE, 100 on EKS and 500 on GKE.
    page_size: usize,
    /// How many times a 401 refreshes the token and sends again.
    refreshes: u32,
}

impl Kube {
    /// `base` is the endpoint as a URL; `ca_pem` the cluster's CA, decoded.
    pub fn new(base: String, ca_pem: &[u8], flavour: Flavour) -> Result<Self, String> {
        let certs: Vec<ureq::tls::Certificate<'static>> = ureq::tls::parse_pem(ca_pem)
            .filter_map(|item| match item {
                Ok(ureq::tls::PemItem::Certificate(cert)) => Some(cert),
                _ => None,
            })
            .collect();
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::Specific(Arc::new(certs))).build();
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .tls_config(tls)
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        let (page_size, refreshes) = match flavour {
            Flavour::Eks => (PAGE_SIZE, 0),
            Flavour::Gke => (500, 2),
        };
        Ok(Kube { agent, base, flavour, page_size, refreshes })
    }

    /// `_kube_get` / `_get`: one page, retried while the failure passes.
    fn get(
        &self,
        url: &str,
        params: &[(&str, String)],
        bearer: &mut String,
        token: &mut dyn FnMut(bool) -> Result<String, Failure>,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<Map<String, Value>, Failure> {
        let path = path_of(url);
        let mut last = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            if should_stop() {
                return Err(Failure::Stopped);
            }
            // google-auth's `AuthorizedSession` answers a 401 by refreshing the token and
            // sending again, twice at most; plain `requests` (EKS) does not.
            let mut refreshes = 0;
            let call = loop {
                let mut request =
                    self.agent.get(url).header("Authorization", &format!("Bearer {bearer}")).header("Accept", "application/json");
                for (k, v) in params {
                    request = request.query(*k, v);
                }
                let call = request.call();
                if call.as_ref().is_ok_and(|r| r.status().as_u16() == 401) && refreshes < self.refreshes {
                    refreshes += 1;
                    *bearer = token(true)?;
                    continue;
                }
                break call;
            };
            let mut response = match call {
                Ok(r) => r,
                Err(e) => {
                    let text = e.to_string();
                    if matches!(e, ureq::Error::Rustls(_) | ureq::Error::Tls(_))
                        || text.contains("certificate")
                        || text.contains("UnknownIssuer")
                    {
                        return Err(KubeError {
                            message: format!("GET {path} failed TLS verification against the cluster CA"),
                            status: None,
                        }
                        .into());
                    }
                    if attempt == MAX_ATTEMPTS {
                        return Err(KubeError { message: format!("GET {path} unreachable: {text}"), status: None }.into());
                    }
                    last = "ConnectionError".into();
                    std::thread::sleep(backoff(attempt, None));
                    continue;
                }
            };
            let status = response.status().as_u16();
            let retry_after = response.headers().get("Retry-After").and_then(|v| v.to_str().ok()).map(str::to_string);
            let body = response.body_mut().read_to_string().unwrap_or_default();
            if status == 200 {
                return match serde_json::from_str::<Value>(&body) {
                    Ok(Value::Object(map)) => Ok(map),
                    Ok(_) => Err(KubeError {
                        message: format!("GET {path} answered HTTP 200 with a body that is not an object"),
                        status: Some(200),
                    }
                    .into()),
                    Err(_) => Err(KubeError {
                        message: format!("GET {path} answered HTTP 200 with a body that is not JSON"),
                        status: Some(200),
                    }
                    .into()),
                };
            }
            let rate_limited = matches!(self.flavour, Flavour::Gke) && status == 403 && is_rate_limit(&body);
            if (RETRY_STATUSES.contains(&status) || rate_limited) && attempt < MAX_ATTEMPTS {
                std::thread::sleep(backoff(attempt, retry_after.as_deref()));
                last = format!("HTTP {status}");
                continue;
            }
            return Err(KubeError {
                message: format!("GET {path} failed with HTTP {status}{}", message(&body, self.flavour)),
                status: Some(if rate_limited { 429 } else { status }),
            }
            .into());
        }
        let message = match self.flavour {
            Flavour::Eks => format!("GET {path} still failing after {MAX_ATTEMPTS} ({last})"),
            Flavour::Gke => format!("GET {path} still failing after {MAX_ATTEMPTS} attempts ({last})"),
        };
        Err(KubeError { message, status: None }.into())
    }

    /// `KubernetesApi.items`: every object a cluster-wide list returns, following
    /// `metadata.continue`. `token(false)` is asked for each page (an EKS token lasts
    /// minutes), `token(true)` for a fresh one after a 401 (GKE).
    pub fn items(
        &self,
        path: &str,
        token: &mut dyn FnMut(bool) -> Result<String, Failure>,
        should_stop: &dyn Fn() -> bool,
    ) -> Result<Vec<Value>, Failure> {
        let mut params: Vec<(&str, String)> = vec![("limit", self.page_size.to_string())];
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut bearer = token(false)?;
            let page = self.get(&format!("{}{path}", self.base), &params, &mut bearer, token, should_stop)?;
            if let Some(Value::Array(items)) = page.get("items") {
                out.extend(items.iter().cloned());
            }
            let next = page.get("metadata").and_then(|m| m.get("continue")).filter(|t| truthy(t)).map(py_str);
            let Some(next) = next else { return Ok(out) };
            if !seen.insert(next.clone()) {
                return Err(KubeError { message: format!("Kubernetes GET {path} repeated a continue token"), status: None }.into());
            }
            params.retain(|(k, _)| *k != "continue");
            params.push(("continue", next));
        }
        Err(KubeError { message: format!("Kubernetes GET {path} still had pages after {MAX_PAGES}"), status: None }.into())
    }
}

// --- what is read off an object ---------------------------------------------------------

/// A Kubernetes controller kind, as (list path, kind in resource_id, the path segment the
/// external id names the kind by). Pods and Jobs are listed for the ones nothing owns.
pub const K8S_KINDS: &[(&str, &str, &str)] = &[
    ("/apis/apps/v1/deployments", "deployment", "apps/deployments"),
    ("/apis/apps/v1/statefulsets", "statefulset", "apps/statefulsets"),
    ("/apis/apps/v1/daemonsets", "daemonset", "apps/daemonsets"),
    ("/apis/batch/v1/cronjobs", "cronjob", "batch/cronjobs"),
    ("/apis/batch/v1/jobs", "job", "batch/jobs"),
    ("/api/v1/pods", "pod", "pods"),
];

/// `x.get(key)` as Python reads `x.get(key) or {}` and the like.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| truthy(x))
}

/// `str(x.get(key) or "")`.
pub fn text(v: &Value, key: &str) -> String {
    get(v, key).map(py_str).unwrap_or_default()
}

/// `x.get(key) or []`, as a slice.
pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// `dict.fromkeys`: in order, each once.
pub fn dedupe<T: PartialEq + Clone>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// (namespace, name) of each ReplicaSet a Deployment owns.
pub fn deployment_replicasets(replicasets: &[Value]) -> BTreeSet<(String, String)> {
    replicasets
        .iter()
        .filter(|rs| {
            list(rs.get("metadata").unwrap_or(&Value::Null), "ownerReferences")
                .iter()
                .any(|o| o.get("kind").and_then(Value::as_str) == Some("Deployment"))
        })
        .map(|rs| {
            let meta = rs.get("metadata").unwrap_or(&Value::Null);
            (text(meta, "namespace"), text(meta, "name"))
        })
        .collect()
}

/// `_folded`: whether a listed workload owns this Job or Pod, so it is not its own.
pub fn folded(path_kind: &str, namespace: &str, meta: &Value, replicasets: Option<&BTreeSet<(String, String)>>) -> bool {
    let into: &[&str] = match path_kind {
        "job" => &["CronJob"],
        "pod" => &["ReplicaSet", "StatefulSet", "DaemonSet", "Job"],
        _ => &[],
    };
    for owner in list(meta, "ownerReferences") {
        let kind = text(owner, "kind");
        if !into.contains(&kind.as_str()) {
            continue;
        }
        if kind == "ReplicaSet"
            && let Some(rs) = replicasets
            && !rs.contains(&(namespace.to_string(), text(owner, "name")))
        {
            continue;
        }
        return true;
    }
    false
}

/// `_pod_spec`.
pub fn pod_spec<'a>(raw: &'a Value, path_kind: &str) -> &'a Value {
    let mut spec = get(raw, "spec").unwrap_or(&Value::Null);
    if path_kind == "pod" {
        return spec;
    }
    if path_kind == "cronjob" {
        spec = get(spec, "jobTemplate").and_then(|j| get(j, "spec")).unwrap_or(&Value::Null);
    }
    get(spec, "template").and_then(|t| get(t, "spec")).unwrap_or(&Value::Null)
}

/// Every container's image as declared, init containers first.
pub fn pod_images(pod: &Value) -> Vec<String> {
    list(pod, "initContainers")
        .iter()
        .chain(list(pod, "containers"))
        .filter(|c| get(c, "image").is_some())
        .map(|c| text(c, "image"))
        .collect()
}

/// `_k8s_last_seen`.
pub fn last_seen(raw: &Value) -> Option<DateTime<FixedOffset>> {
    let status = get(raw, "status").unwrap_or(&Value::Null);
    let mut times: Vec<Option<DateTime<FixedOffset>>> = list(status, "conditions")
        .iter()
        .flat_map(|c| ["lastUpdateTime", "lastTransitionTime"].map(|k| timestamp(c.get(k))))
        .collect();
    times.push(timestamp(status.get("lastScheduleTime")));
    times.push(timestamp(status.get("startTime")));
    times.push(timestamp(get(raw, "metadata").and_then(|m| m.get("creationTimestamp"))));
    first_max(times.into_iter().flatten())
}

/// Python's `max`: the first of equal items.
pub fn first_max<T: PartialOrd>(items: impl IntoIterator<Item = T>) -> Option<T> {
    items.into_iter().fold(None, |best, t| match best {
        Some(b) if t <= b => Some(b),
        _ => Some(t),
    })
}

/// `_timestamp`: an RFC 3339 time as Google and Kubernetes write it, at most
/// microseconds kept, or None.
pub fn timestamp(value: Option<&Value>) -> Option<DateTime<FixedOffset>> {
    let text = value?.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let text = text.replace('Z', "+00:00");
    let text = match text.split_once('.') {
        Some((head, rest)) => {
            let zone_at = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let (digits, zone) = rest.split_at(zone_at);
            format!("{head}.{}{zone}", &digits[..digits.len().min(6)])
        }
        None => text,
    };
    DateTime::parse_from_rfc3339(&text)
        .or_else(|_| DateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M%:z"))
        .ok()
}

/// `fnmatchcase`: `*`, `?` and `[...]`.
pub fn fnmatch(name: &str, pattern: &str) -> bool {
    let mut re = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            '[' => {
                let mut class = String::new();
                let mut closed = false;
                for d in chars.by_ref() {
                    if d == ']' && !class.is_empty() {
                        closed = true;
                        break;
                    }
                    class.push(d);
                }
                if closed {
                    let class = match class.strip_prefix('!') {
                        Some(rest) => format!("^{}", rest.replace('\\', "\\\\")),
                        None => class.replace('\\', "\\\\"),
                    };
                    re.push_str(&format!("[{class}]"));
                } else {
                    re.push_str(&regex::escape(&format!("[{class}")));
                }
            }
            other => re.push_str(&regex::escape(&other.to_string())),
        }
    }
    re.push('$');
    regex::Regex::new(&format!("(?s){re}")).is_ok_and(|r| r.is_match(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timestamps_read_as_python_reads_them() {
        let t = |s: &str| timestamp(Some(&json!(s))).map(|t| t.to_rfc3339());
        assert_eq!(t("2026-12-02T08:00:00.123456789Z").as_deref(), Some("2026-12-02T08:00:00.123456+00:00"));
        assert_eq!(t("2026-12-03T00:00:00+02:00").as_deref(), Some("2026-12-03T00:00:00+02:00"));
        assert_eq!(t("2026-12-03T00:00:00"), None);
        assert_eq!(t("soon"), None);
    }

    #[test]
    fn fnmatch_is_fnmatchcase() {
        assert!(fnmatch("serverless-x", "serverless-*"));
        assert!(fnmatch("fun", "f?n"));
        assert!(!fnmatch("Fun", "f?n"));
        assert!(fnmatch("a1", "a[0-9]"));
        assert!(!fnmatch("a1", "a[!0-9]"));
    }

    #[test]
    fn a_pod_folds_into_a_deployments_replicaset_only() {
        let rs: BTreeSet<_> = [("ns".to_string(), "web-1".to_string())].into();
        let meta = |owner: &str| json!({"ownerReferences": [{"kind": "ReplicaSet", "name": owner}]});
        assert!(folded("pod", "ns", &meta("web-1"), Some(&rs)));
        assert!(!folded("pod", "ns", &meta("canary-1"), Some(&rs)));
        assert!(folded("pod", "ns", &meta("canary-1"), None));
        assert!(!folded("deployment", "ns", &meta("web-1"), None));
    }
}
