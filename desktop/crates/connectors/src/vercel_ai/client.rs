//! Vercel's REST API, as far as a discovery scan needs it. Port of
//! `discovery/cloud/vercel_ai/client.py`, whose module docstring is the spec: three
//! inventory GETs (projects, each project's env, the team's integration configurations),
//! the extra signals (shared env, the team's slug, Agent Runs on the dashboard host, the
//! Observability Plus query, one deployment's package.json), names only, never values.
//!
//! Every call carries `teamId` except Agent Runs, is retried on a dropped connection or a
//! 429/5xx (`discovery/retry.py`: five attempts, `Retry-After` or `X-RateLimit-Reset`,
//! else jittered exponential backoff), and never follows a redirect.
//!
//! TEST HOOK. With `DECKARD_TEST_GOOGLE_ENDPOINT` set, `https://HOST/PATH` goes to
//! `{endpoint}/__host/HOST/PATH`, as for Google: the harness's fakes.

use std::collections::BTreeSet;
use std::io::Read;
use std::time::Duration;

use base64::Engine;
use regex::Regex;
use serde_json::{Value, json};

use crate::google_http::{TEST_ENDPOINT_ENV_VAR, encode};

pub const API_BASE_URL: &str = "https://api.vercel.com";
pub const DASHBOARD_BASE_URL: &str = "https://vercel.com";
pub const PROJECTS_PATH: &str = "/v10/projects";
pub const INTEGRATIONS_PATH: &str = "/v1/integrations/configurations";
pub const SHARED_ENV_PATH: &str = "/v1/env";
pub const AGENT_RUNS_PATH: &str = "/api/observability/agent-runs";
pub const OBSERVABILITY_QUERY_PATH: &str = "/v2/observability/query";
const PROJECTS_PAGE_LIMIT: usize = 100;
pub const OBSERVABILITY_QUERY_LIMIT: usize = 100;
const MAX_PACKAGE_JSON_BYTES: usize = 512 * 1024;
const PACKAGE_JSON_PATHS: &[&[&str]] = &[&["src", "package.json"], &["package.json"]];
const GIT_META_PREFIXES: &[&str] = &["github", "gitlab", "bitbucket"];

// `discovery/retry.py`.
const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];
const MAX_ATTEMPTS: u32 = 5;
const BACKOFF_BASE_SECONDS: f64 = 1.0;
const BACKOFF_CAP_SECONDS: f64 = 30.0;

/// Why a call did not give an answer.
#[derive(Debug, Clone)]
pub enum Fail {
    /// `VercelError`: Vercel answered, with this status, or the answer was unusable.
    Vercel { message: String, status: Option<u16>, code: String },
    /// A requests exception (`ConnectionError`, `ReadTimeout`, `SSLError`), by type.
    Network { kind: &'static str, message: String },
    /// `DiscoveryConfigurationError`.
    Configuration(String),
    /// `ScanStopped`.
    Stopped,
}

impl Fail {
    pub fn status(&self) -> Option<u16> {
        match self {
            Fail::Vercel { status, .. } => *status,
            _ => None,
        }
    }

    /// `_failure`: a status or an exception type, never the text.
    pub fn short(&self) -> String {
        match self {
            Fail::Vercel { status: Some(s), code, .. } => {
                format!("HTTP {s}{}", if code.is_empty() { String::new() } else { format!(" ({code})") })
            }
            Fail::Vercel { .. } => "VercelError".into(),
            Fail::Network { kind, .. } => (*kind).into(),
            Fail::Configuration(_) => "DiscoveryConfigurationError".into(),
            Fail::Stopped => "ScanStopped".into(),
        }
    }

    /// Whether a connector's `except (VercelError, requests.RequestException)` catches it.
    pub fn is_call_failure(&self) -> bool {
        matches!(self, Fail::Vercel { .. } | Fail::Network { .. })
    }
}

pub struct Settings {
    pub team_id: String,
    pub access_token: String,
    pub read_deployment_sources: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeploymentRef {
    pub id: String,
    pub from_git: bool,
}

#[derive(Debug, Clone)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub activity_ms: Vec<i64>,
    pub production_deployment: Option<DeploymentRef>,
}

/// ("until", "<timestamp>") or ("from", "<token>").
pub type Cursor = (&'static str, String);

pub struct ProjectPage {
    pub projects: Vec<Project>,
    pub next: Option<Cursor>,
    pub unaddressable: usize,
}

pub struct EnvVarName {
    pub key: String,
    pub targets: Vec<String>,
}

pub struct ProjectEnv {
    pub names: Vec<EnvVarName>,
    pub hidden_production_count: i64,
    pub more_pages: bool,
}

pub struct SharedEnvVarName {
    pub key: String,
    pub targets: Vec<String>,
    pub project_ids: BTreeSet<String>,
}

pub struct SharedEnv {
    pub names: Vec<SharedEnvVarName>,
    pub more_pages: bool,
}

pub struct IntegrationConfiguration {
    pub slug: String,
    pub integration_id: Option<String>,
    pub tag_ids: BTreeSet<String>,
    pub project_ids: Option<BTreeSet<String>>,
    pub active: bool,
}

impl IntegrationConfiguration {
    pub fn covers(&self, project_id: &str) -> bool {
        self.project_ids.as_ref().is_none_or(|ids| ids.contains(project_id))
    }
}

pub struct AgentRunsProject {
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub runs: Option<i64>,
}

pub struct MetricGroup {
    pub dimensions: Vec<(String, String)>,
    pub count: Option<f64>,
}

impl MetricGroup {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.dimensions.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

pub struct MetricAnswer {
    pub groups: Vec<MetricGroup>,
    pub at_limit: bool,
}

pub struct PackageManifest {
    pub path: String,
    pub dependency_names: BTreeSet<String>,
}

struct Response {
    status: u16,
    content_type: Option<String>,
    retry_after: Option<String>,
    rate_limit_reset: Option<String>,
    body: Vec<u8>,
}

impl Response {
    fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// One team, one token. Every read a scan makes of Vercel.
pub struct Client<'a> {
    settings: &'a Settings,
    agent: ureq::Agent,
    test_endpoint: Option<String>,
    should_stop: &'a mut dyn FnMut() -> bool,
}

impl<'a> Client<'a> {
    pub fn new(settings: &'a Settings, should_stop: &'a mut dyn FnMut() -> bool) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(50)))
            .timeout_recv_body(Some(Duration::from_secs(50)))
            .build()
            .into();
        Client {
            settings,
            agent,
            test_endpoint: std::env::var(TEST_ENDPOINT_ENV_VAR).ok().filter(|v| !v.is_empty()),
            should_stop,
        }
    }

    /// The connector's `_checkpoint`.
    pub fn checkpoint(&mut self) -> Result<(), Fail> {
        if (self.should_stop)() { Err(Fail::Stopped) } else { Ok(()) }
    }

    pub fn now(&self) -> f64 {
        chrono::Utc::now().timestamp_micros() as f64 / 1e6
    }

    pub fn projects_page(&mut self, cursor: Option<&Cursor>) -> Result<ProjectPage, Fail> {
        let mut params = vec![("limit", PROJECTS_PAGE_LIMIT.to_string())];
        if let Some((k, v)) = cursor {
            params.push((k, v.clone()));
        }
        let resp = self.get(PROJECTS_PATH, params)?;
        if resp.status == 404 {
            return Err(Fail::Configuration(
                "Vercel found no team for the source's team_id. Use the team's ID (it starts team_), shown under the \
                 team's Settings > General, and a token created with access to that team."
                    .into(),
            ));
        }
        if resp.status != 200 {
            return Err(error(
                &resp,
                "GET",
                PROJECTS_PATH,
                ". Vercel refused the access_token for this team: the token is invalid, expired or revoked (Vercel \
                 answers 403, not 401, for a bad token), or it cannot see team_id because it was created for a \
                 different team or its user is not a member (a viewer role is enough to list projects). Create a new \
                 token under Account Settings > Tokens, scoped to the team",
            ));
        }
        projects_page_from(&resp)
    }

    pub fn project_env(&mut self, project_id: &str) -> Result<ProjectEnv, Fail> {
        let path = format!("{PROJECTS_PATH}/{}/env", segment(project_id));
        let resp = self.get(&path, vec![])?;
        if resp.status != 200 {
            return Err(error(
                &resp,
                "GET",
                &path,
                ". The token can list this project but not read its environment variables: its user needs a team \
                 role that can view this project",
            ));
        }
        env_from(&resp, &path)
    }

    /// None when the token may not read them (403).
    pub fn integration_configurations(&mut self) -> Result<Option<Vec<IntegrationConfiguration>>, Fail> {
        let resp = self.get(INTEGRATIONS_PATH, vec![("view", "account".into())])?;
        if resp.status == 403 {
            return Ok(None);
        }
        if resp.status != 200 {
            return Err(error(&resp, "GET", INTEGRATIONS_PATH, ""));
        }
        configurations_from(&resp).map(Some)
    }

    pub fn shared_env(&mut self) -> Result<SharedEnv, Fail> {
        let resp = self.get(SHARED_ENV_PATH, vec![])?;
        if resp.status != 200 {
            return Err(error(&resp, "GET", SHARED_ENV_PATH, ""));
        }
        shared_env_from(&resp)
    }

    pub fn team_slug(&mut self) -> Result<String, Fail> {
        let path = format!("/v2/teams/{}", segment(&self.settings.team_id));
        let resp = self.get(&path, vec![])?;
        if resp.status != 200 {
            return Err(error(&resp, "GET", &path, ""));
        }
        let payload = json_of(&resp, "GET", &path)?;
        match payload.get("slug").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(slug) => Ok(slug.to_string()),
            None => Err(malformed(&resp, "GET", &path, "a team with a slug")),
        }
    }

    pub fn agent_runs_projects(&mut self, team_slug: &str, window: (i64, i64)) -> Result<Vec<AgentRunsProject>, Fail> {
        let params = vec![
            ("teamSlug", team_slug.to_string()),
            ("view", "team".into()),
            ("environment", "production".into()),
            ("from", window.0.to_string()),
            ("to", window.1.to_string()),
        ];
        let resp = self.send("GET", DASHBOARD_BASE_URL, AGENT_RUNS_PATH, params, None, false)?;
        if resp.status != 200 {
            return Err(error(&resp, "GET", AGENT_RUNS_PATH, ""));
        }
        agent_runs_from(&resp)
    }

    pub fn observability_query(
        &mut self,
        metric: &str,
        group_by: &[&str],
        window: (&str, &str),
        granularity: (&str, i64),
        filter: Option<&str>,
    ) -> Result<MetricAnswer, Fail> {
        let mut body = json!({
            "scope": {"type": "owner", "ownerId": self.settings.team_id},
            "metric": metric,
            "aggregation": "sum",
            "groupBy": group_by,
            "startTime": window.0,
            "endTime": window.1,
            "granularity": {granularity.0: granularity.1},
            "limit": OBSERVABILITY_QUERY_LIMIT,
        });
        if let Some(f) = filter.filter(|f| !f.is_empty()) {
            body["filter"] = json!(f);
        }
        let resp = self.send("POST", API_BASE_URL, OBSERVABILITY_QUERY_PATH, vec![], Some(&body), true)?;
        if resp.status != 200 {
            return Err(error(&resp, "POST", OBSERVABILITY_QUERY_PATH, ""));
        }
        metric_answer_from(&resp, metric, group_by)
    }

    pub fn deployment_package_json(&mut self, deployment_id: &str) -> Result<Option<PackageManifest>, Fail> {
        let files = format!("/v6/deployments/{}/files", segment(deployment_id));
        let resp = self.get(&files, vec![])?;
        if resp.status != 200 {
            return Err(error(&resp, "GET", &files, ""));
        }
        let tree = json_of(&resp, "GET", &files)?;
        let Some((path, file_id)) = package_json_in(&tree, &resp, &files)? else { return Ok(None) };
        self.checkpoint()?;
        let contents = format!("/v8/deployments/{}/files/{}", segment(deployment_id), segment(&file_id));
        let resp = self.get(&contents, vec![])?;
        if resp.status != 200 {
            return Err(error(&resp, "GET", &contents, ""));
        }
        Ok(Some(PackageManifest { path, dependency_names: dependency_names(&resp, &contents)? }))
    }

    fn get(&mut self, path: &str, params: Vec<(&str, String)>) -> Result<Response, Fail> {
        self.send("GET", API_BASE_URL, path, params, None, true)
    }

    fn url(&self, url: &str) -> String {
        let Some(endpoint) = &self.test_endpoint else { return url.to_string() };
        let rest = url.strip_prefix("https://").unwrap_or(url);
        format!("{}/__host/{rest}", endpoint.trim_end_matches('/'))
    }

    /// One call, retried when the failure passes.
    fn send(
        &mut self,
        method: &str,
        base_url: &str,
        path: &str,
        mut params: Vec<(&str, String)>,
        body: Option<&Value>,
        with_team_id: bool,
    ) -> Result<Response, Fail> {
        if with_team_id {
            params.push(("teamId", self.settings.team_id.clone()));
        }
        let query: Vec<String> = params.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
        let mut url = self.url(&format!("{base_url}{path}"));
        if !query.is_empty() {
            url = format!("{url}?{}", query.join("&"));
        }
        let host = base_url.split_once("://").map_or(base_url, |(_, h)| h);
        let auth = format!("Bearer {}", self.settings.access_token);
        for attempt in 1..=MAX_ATTEMPTS {
            let result = if method == "POST" {
                let text = python_json(body.unwrap_or(&Value::Null));
                self.agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json")
                    .send(text.as_bytes())
            } else {
                self.agent.get(&url).header("Authorization", &auth).header("Accept", "application/json").call()
            };
            let resp = match result {
                Ok(mut r) => {
                    let header = |name: &str| r.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
                    let (content_type, retry_after, rate_limit_reset) =
                        (header("content-type"), header("retry-after"), header("x-ratelimit-reset"));
                    let mut bytes = Vec::new();
                    match r.body_mut().as_reader().read_to_end(&mut bytes) {
                        Ok(_) => Ok(Response { status: r.status().as_u16(), content_type, retry_after, rate_limit_reset, body: bytes }),
                        Err(_) => Err("ConnectionError"),
                    }
                }
                Err(ureq::Error::Timeout(_)) => Err("ReadTimeout"),
                Err(ureq::Error::Tls(_)) | Err(ureq::Error::Rustls(_)) => {
                    return Err(Fail::Network {
                        kind: "SSLError",
                        message: format!(
                            "Vercel {method} {path}: TLS verification failed (SSLError). If the engine reaches the \
                             internet through a TLS-inspecting proxy, give the engine that proxy's CA \
                             (REQUESTS_CA_BUNDLE)."
                        ),
                    });
                }
                Err(_) => Err("ConnectionError"),
            };
            match resp {
                Err(kind) => {
                    if attempt < MAX_ATTEMPTS {
                        self.pause(backoff_seconds(attempt, None))?;
                        continue;
                    }
                    return Err(Fail::Network {
                        kind,
                        message: format!(
                            "Vercel {method} {path} unreachable after {MAX_ATTEMPTS} attempts ({kind}). The engine \
                             needs outbound HTTPS to {host}."
                        ),
                    });
                }
                Ok(resp) => {
                    if RETRY_STATUSES.contains(&resp.status) && attempt < MAX_ATTEMPTS {
                        let wait = self.retry_after(&resp);
                        self.pause(backoff_seconds(attempt, wait.as_deref()))?;
                        continue;
                    }
                    return Ok(resp);
                }
            }
        }
        unreachable!("the last attempt returns")
    }

    fn pause(&mut self, seconds: f64) -> Result<(), Fail> {
        self.checkpoint()?;
        std::thread::sleep(Duration::from_secs_f64(seconds.max(0.0)));
        Ok(())
    }

    fn retry_after(&self, resp: &Response) -> Option<String> {
        if let Some(r) = resp.retry_after.as_ref().filter(|r| !r.is_empty()) {
            return Some(r.clone());
        }
        let reset = resp.rate_limit_reset.as_ref().filter(|r| !r.is_empty())?;
        let reset: f64 = reset.trim().parse().ok()?;
        Some(format!("{}", (reset - self.now()).max(0.0)))
    }
}

/// `backoff_seconds`.
fn backoff_seconds(attempt: u32, retry_after: Option<&str>) -> f64 {
    if let Some(r) = retry_after.and_then(|r| r.trim().parse::<f64>().ok()) {
        return r.min(BACKOFF_CAP_SECONDS);
    }
    let window = (BACKOFF_BASE_SECONDS * 2f64.powi(attempt as i32 - 1)).min(BACKOFF_CAP_SECONDS);
    rand::random::<f64>() * window
}

/// `json.dumps` with its default separators, as requests sends `json=`.
fn python_json(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let items: Vec<String> = m.iter().map(|(k, v)| format!("{}: {}", Value::String(k.clone()), python_json(v))).collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(python_json).collect::<Vec<_>>().join(", ")),
        other => other.to_string(),
    }
}

/// `quote(value, safe="")`.
fn segment(value: &str) -> String {
    encode(value).replace('+', "%20")
}

fn json_of(resp: &Response, method: &str, path: &str) -> Result<Value, Fail> {
    resp.json().ok_or_else(|| Fail::Vercel {
        message: format!(
            "Vercel {method} {path} answered HTTP {} with a body that is not JSON ({}). Something between the engine \
             and Vercel answered instead.",
            resp.status,
            resp.content_type.as_deref().filter(|c| !c.is_empty()).unwrap_or("no content type")
        ),
        status: Some(resp.status),
        code: String::new(),
    })
}

fn malformed(resp: &Response, method: &str, path: &str, expected: &str) -> Fail {
    Fail::Vercel {
        message: format!("Vercel {method} {path} answered HTTP {} with JSON that is not {expected}.", resp.status),
        status: Some(resp.status),
        code: String::new(),
    }
}

/// `_error`: the status, Vercel's error code, and a hint.
fn error(resp: &Response, method: &str, path: &str, forbidden: &str) -> Fail {
    let code = resp
        .json()
        .and_then(|b| b.get("error").and_then(|e| e.get("code")).and_then(Value::as_str).map(str::to_string))
        .filter(|c| Regex::new(r"^[A-Za-z0-9_.\-]{1,64}$").unwrap().is_match(c))
        .unwrap_or_default();
    let suffix = if code.is_empty() { String::new() } else { format!(" ({code})") };
    let hint = match resp.status {
        401 => ". The access_token was rejected: it is invalid, expired or revoked. Create a new token under Account \
                Settings > Tokens, scoped to the team",
        403 => forbidden,
        429 => ". Vercel's rate limit held through every retry; scan less often",
        _ => "",
    };
    Fail::Vercel {
        message: format!("Vercel {method} {path} failed with HTTP {}{suffix}{hint}", resp.status),
        status: Some(resp.status),
        code,
    }
}

/// Python truthiness of a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn projects_page_from(resp: &Response) -> Result<ProjectPage, Fail> {
    let payload = json_of(resp, "GET", PROJECTS_PATH)?;
    let (raw, pagination) = match &payload {
        Value::Object(o) if o.get("projects").is_some_and(Value::is_array) => {
            (o["projects"].as_array().unwrap().clone(), o.get("pagination").cloned())
        }
        Value::Array(a) => (a.clone(), None),
        _ => return Err(malformed(resp, "GET", PROJECTS_PATH, "a list of projects")),
    };
    let mut projects = Vec::new();
    let mut unaddressable = 0;
    for entry in &raw {
        match project_from(entry) {
            Some(p) => projects.push(p),
            None => unaddressable += 1,
        }
    }
    Ok(ProjectPage { projects, next: cursor_from(pagination.as_ref()), unaddressable })
}

fn project_from(raw: &Value) -> Option<Project> {
    let o = raw.as_object()?;
    let id = o.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?.to_string();
    let name = o.get("name").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map_or(id.clone(), str::to_string);
    let mut activity = vec![ms(o.get("updatedAt"))];
    let production = o.get("targets").and_then(Value::as_object).and_then(|t| t.get("production"));
    if let Some(p) = production.and_then(Value::as_object) {
        activity.extend([ms(p.get("readyAt")), ms(p.get("createdAt"))]);
    }
    let deployments = o.get("latestDeployments");
    for d in deployments.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        activity.extend([ms(d.get("readyAt")), ms(d.get("createdAt"))]);
    }
    Some(Project {
        id,
        name,
        activity_ms: activity.into_iter().flatten().collect(),
        production_deployment: production_deployment(production, deployments),
    })
}

fn production_deployment(production: Option<&Value>, latest: Option<&Value>) -> Option<DeploymentRef> {
    let candidates: Vec<&Value> = match (production, latest) {
        (Some(p @ Value::Object(_)), _) => vec![p],
        (_, Some(Value::Array(list))) => {
            let mut c: Vec<&Value> =
                list.iter().filter(|d| d.is_object() && d.get("target").and_then(Value::as_str) == Some("production")).collect();
            c.sort_by_key(|d| std::cmp::Reverse(ms(d.get("createdAt")).unwrap_or(0)));
            c
        }
        _ => vec![],
    };
    for d in candidates {
        let id = if truthy(d.get("id")) { d.get("id") } else { d.get("uid") };
        if let Some(id) = id.and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
            let from_git = d.get("meta").and_then(Value::as_object).is_some_and(|m| {
                m.keys().any(|k| GIT_META_PREFIXES.iter().any(|p| k.to_lowercase().starts_with(p)))
            });
            return Some(DeploymentRef { id: id.to_string(), from_git });
        }
    }
    None
}

/// `_ms`: an epoch-milliseconds timestamp, or None.
fn ms(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_number()?;
    let f = n.as_f64()?;
    if f <= 0.0 {
        return None;
    }
    Some(n.as_i64().unwrap_or(f.trunc() as i64))
}

fn cursor_from(pagination: Option<&Value>) -> Option<Cursor> {
    match pagination?.as_object()?.get("next")? {
        Value::Number(n) => Some(("until", n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0).trunc() as i64).to_string())),
        Value::String(s) if !s.trim().is_empty() => Some(("from", s.clone())),
        _ => None,
    }
}

fn targets(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => vec![],
    }
}

fn more_pages(payload: &Value) -> bool {
    payload.get("pagination").and_then(Value::as_object).is_some_and(|p| p.get("next").is_some_and(|n| !n.is_null()))
}

fn env_from(resp: &Response, path: &str) -> Result<ProjectEnv, Fail> {
    let payload = json_of(resp, "GET", path)?;
    let (mut hidden, mut more) = (0, false);
    let entries: Vec<Value> = match &payload {
        Value::Object(o) if o.get("envs").is_some_and(Value::is_array) => {
            if let Some(n) = o.get("hiddenProductionEnvCount").and_then(Value::as_i64) {
                hidden = n;
            }
            more = more_pages(&payload);
            o["envs"].as_array().unwrap().clone()
        }
        Value::Array(a) => a.clone(),
        Value::Object(o) if o.get("key").is_some_and(Value::is_string) => vec![payload.clone()],
        _ => return Err(malformed(resp, "GET", path, "a list of environment variables")),
    };
    let names = entries
        .iter()
        .filter_map(|e| Some(EnvVarName { key: e.as_object()?.get("key")?.as_str()?.to_string(), targets: targets(e.get("target")) }))
        .collect();
    Ok(ProjectEnv { names, hidden_production_count: hidden, more_pages: more })
}

fn shared_env_from(resp: &Response) -> Result<SharedEnv, Fail> {
    let payload = json_of(resp, "GET", SHARED_ENV_PATH)?;
    let (entries, more) = match &payload {
        Value::Object(o) if o.get("data").is_some_and(Value::is_array) => (o["data"].as_array().unwrap().clone(), more_pages(&payload)),
        Value::Array(a) => (a.clone(), false),
        _ => return Err(malformed(resp, "GET", SHARED_ENV_PATH, "a list of shared variables")),
    };
    let mut names = Vec::new();
    for e in &entries {
        let Some(key) = e.as_object().and_then(|o| o.get("key")).and_then(Value::as_str) else { continue };
        if truthy(e.get("deletedAt")) {
            continue;
        }
        let project_ids = match e.get("projectId") {
            Some(Value::String(s)) => BTreeSet::from([s.clone()]),
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => BTreeSet::new(),
        };
        names.push(SharedEnvVarName { key: key.to_string(), targets: targets(e.get("target")), project_ids });
    }
    Ok(SharedEnv { names, more_pages: more })
}

fn configurations_from(resp: &Response) -> Result<Vec<IntegrationConfiguration>, Fail> {
    let payload = json_of(resp, "GET", INTEGRATIONS_PATH)?;
    let entries = match &payload {
        Value::Object(o) if o.get("configurations").is_some_and(Value::is_array) => o["configurations"].as_array().unwrap().clone(),
        Value::Array(a) => a.clone(),
        _ => return Err(malformed(resp, "GET", INTEGRATIONS_PATH, "a list of integration configurations")),
    };
    Ok(entries
        .iter()
        .filter(|e| e.is_object())
        .map(|e| {
            let mut tag_ids = BTreeSet::new();
            for holder in [Some(e), e.get("integration")].into_iter().flatten() {
                for t in holder.get("tagIds").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    tag_ids.insert(t.to_string());
                }
            }
            IntegrationConfiguration {
                slug: e.get("slug").and_then(Value::as_str).map(|s| s.trim().to_lowercase()).unwrap_or_default(),
                integration_id: e.get("integrationId").and_then(Value::as_str).map(str::to_string),
                tag_ids,
                project_ids: e
                    .get("projects")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()),
                active: !truthy(e.get("deletedAt")) && !truthy(e.get("disabledAt")),
            }
        })
        .collect())
}

fn first_string(entry: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| entry.get(*k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string))
}

fn first_count(entry: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| {
        let n = entry.get(*k)?.as_number()?;
        Some(n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0).trunc() as i64))
    })
}

fn agent_runs_from(resp: &Response) -> Result<Vec<AgentRunsProject>, Fail> {
    let payload = json_of(resp, "GET", AGENT_RUNS_PATH)?;
    let entries = payload
        .get("projects")
        .filter(|p| p.is_array())
        .or_else(|| payload.get("items"))
        .and_then(Value::as_array)
        .ok_or_else(|| malformed(resp, "GET", AGENT_RUNS_PATH, "a list of projects"))?;
    let mut found = Vec::new();
    for entry in entries.iter().filter(|e| e.is_object()) {
        let project = entry.get("project");
        let nested = project.filter(|p| p.is_object()).cloned().unwrap_or(json!({}));
        let project_id = first_string(entry, &["projectId"]).or_else(|| first_string(&nested, &["id"]));
        let project_name = first_string(entry, &["projectName", "name"])
            .or_else(|| first_string(&nested, &["name"]))
            .or_else(|| project.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string))
            .or_else(|| first_string(entry, &["id"]));
        if project_id.is_none() && project_name.is_none() {
            continue;
        }
        found.push(AgentRunsProject { project_id, project_name, runs: first_count(entry, &["runs", "runCount", "totalRuns"]) });
    }
    Ok(found)
}

/// `rollup_column`.
fn rollup_column(metric: &str) -> String {
    format!("{metric}_sum").replace(['.', '/'], "_")
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn metric_answer_from(resp: &Response, metric: &str, group_by: &[&str]) -> Result<MetricAnswer, Fail> {
    let payload = json_of(resp, "POST", OBSERVABILITY_QUERY_PATH)?;
    let mut rows: Option<&Value> = None;
    if let Value::Object(o) = &payload {
        rows = o.get("summary");
        if !rows.and_then(Value::as_array).is_some_and(|r| !r.is_empty()) {
            if let Some(data) = o.get("data") {
                rows = Some(data);
            }
        }
    }
    let rows = rows.and_then(Value::as_array).ok_or_else(|| malformed(resp, "POST", OBSERVABILITY_QUERY_PATH, "grouped metric rows"))?;
    let column = rollup_column(metric);
    let mut totals: Vec<(Vec<(String, String)>, Option<f64>)> = Vec::new();
    for row in rows.iter().filter(|r| r.is_object()) {
        let dims: Vec<(String, String)> = group_by
            .iter()
            .filter_map(|name| row.get(*name).and_then(Value::as_str).map(|v| (name.to_string(), v.to_string())))
            .collect();
        if dims.is_empty() {
            continue;
        }
        let count = number(row.get(&column));
        match totals.iter_mut().find(|(d, _)| *d == dims) {
            Some((_, total)) => *total = total.zip(count).map(|(a, b)| a + b),
            None => totals.push((dims, count)),
        }
    }
    Ok(MetricAnswer {
        groups: totals.into_iter().map(|(dimensions, count)| MetricGroup { dimensions, count }).collect(),
        at_limit: rows.len() >= OBSERVABILITY_QUERY_LIMIT,
    })
}

fn package_json_in(tree: &Value, resp: &Response, path: &str) -> Result<Option<(String, String)>, Fail> {
    let Some(tree) = tree.as_array() else { return Err(malformed(resp, "GET", path, "a file tree")) };
    for wanted in PACKAGE_JSON_PATHS {
        let mut level: Option<&Vec<Value>> = Some(tree);
        let mut node: Option<&Value> = None;
        for part in *wanted {
            node = level.and_then(|l| l.iter().find(|n| n.is_object() && n.get("name").and_then(Value::as_str) == Some(part)));
            let Some(n) = node else { break };
            level = n.get("children").and_then(Value::as_array);
        }
        if let Some(n) = node.filter(|n| n.get("type").and_then(Value::as_str) == Some("file")) {
            if let Some(uid) = n.get("uid").and_then(Value::as_str).filter(|u| !u.trim().is_empty()) {
                return Ok(Some((wanted.join("/"), uid.to_string())));
            }
        }
    }
    Ok(None)
}

fn dependency_names(resp: &Response, path: &str) -> Result<BTreeSet<String>, Fail> {
    let payload = json_of(resp, "GET", path)?;
    let encoded = match &payload {
        Value::Object(o) => ["data", "content", "contents"].iter().find_map(|k| o.get(*k).and_then(Value::as_str)),
        Value::String(s) => Some(s.as_str()),
        _ => None,
    };
    let Some(encoded) = encoded else { return Err(malformed(resp, "GET", path, "base64 file contents")) };
    let fail = |what: String| Fail::Vercel { message: format!("Vercel GET {path}: {what}"), status: Some(resp.status), code: String::new() };
    if encoded.chars().count() > MAX_PACKAGE_JSON_BYTES * 4 / 3 + 4 {
        return Err(fail(format!("package.json is larger than {} KiB, so it was not read.", MAX_PACKAGE_JSON_BYTES / 1024)));
    }
    // b64decode(validate=False) drops anything outside the alphabet.
    let cleaned: String = encoded.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')).collect();
    let manifest: Value = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| fail("package.json is not base64 JSON, so it was not read.".into()))?;
    let Some(manifest) = manifest.as_object() else {
        return Err(fail("package.json is not a JSON object, so it was not read.".into()));
    };
    let mut names = BTreeSet::new();
    for section in ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"] {
        if let Some(block) = manifest.get(section).and_then(Value::as_object) {
            names.extend(block.keys().cloned());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(body: &str) -> Response {
        Response { status: 200, content_type: None, retry_after: None, rate_limit_reset: None, body: body.as_bytes().to_vec() }
    }

    #[test]
    fn projects_read_their_activity_and_production_deployment() {
        let page = projects_page_from(&resp(
            r#"{"projects": [
                {"id": "prj_1", "name": " ", "updatedAt": 5, "latestDeployments": [
                    {"id": "dpl_old", "target": "production", "createdAt": 10},
                    {"uid": "dpl_new", "target": "production", "createdAt": 20, "meta": {"githubCommitSha": "x"}}]},
                {"name": "no id"}],
              "pagination": {"next": 1700000000000.0}}"#,
        ))
        .unwrap();
        assert_eq!(page.unaddressable, 1);
        let p = &page.projects[0];
        assert_eq!(p.name, "prj_1");
        assert_eq!(p.activity_ms.iter().max(), Some(&20));
        assert_eq!(p.production_deployment, Some(DeploymentRef { id: "dpl_new".into(), from_git: true }));
        assert_eq!(page.next, Some(("until", "1700000000000".into())));
    }

    #[test]
    fn metric_rows_sum_per_group() {
        let answer = metric_answer_from(
            &resp(
                r#"{"summary": [], "data": [
                {"project_name": "a", "request_hostname": "api.openai.com", "vercel_external_api_request_count_sum": 2},
                {"project_name": "a", "request_hostname": "api.openai.com", "vercel_external_api_request_count_sum": "3"},
                {"other": 1}]}"#,
            ),
            "vercel.external_api_request.count",
            &["project_name", "request_hostname"],
        )
        .unwrap();
        assert_eq!(answer.groups.len(), 1);
        assert_eq!(answer.groups[0].count, Some(5.0));
    }

    #[test]
    fn a_package_json_gives_only_its_dependency_names() {
        let encoded = base64::engine::general_purpose::STANDARD.encode(r#"{"dependencies": {"ai": "1"}, "devDependencies": {"x": "2"}, "scripts": {}}"#);
        let names = dependency_names(&resp(&json!({"data": encoded}).to_string()), "/p").unwrap();
        assert_eq!(names, BTreeSet::from(["ai".to_string(), "x".to_string()]));
    }

    #[test]
    fn errors_carry_the_code_and_hint() {
        let mut r = resp(r#"{"error": {"code": "forbidden", "message": "Not authorized"}}"#);
        r.status = 401;
        assert_eq!(
            error(&r, "GET", "/v1/env", "").short(),
            "HTTP 401 (forbidden)"
        );
        assert_eq!(python_json(&json!({"a": [1, 2], "b": "c"})), r#"{"a": [1, 2], "b": "c"}"#);
    }
}
