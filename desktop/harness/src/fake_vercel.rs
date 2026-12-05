//! A fake Vercel that answers the calls the vercel_ai connector makes, from fixture files
//! under `fixtures/vercel/`: `api.vercel.com` (projects, env, integrations, shared env,
//! teams, the Observability Plus query, deployment files) and the dashboard host
//! `vercel.com` (Agent Runs).
//!
//! The engine reaches it through the TLS-intercepting proxy at the real host names; the
//! port through `DECKARD_TEST_GOOGLE_ENDPOINT` (`/__host/<host>/<path>`), as for Google.
//!
//! TOKENS. `vercel-bad-token` is refused 403 `forbidden` on every call (Vercel's answer for
//! an invalid token), `vercel-revoked-token` 401; any other bearer token is accepted, and
//! a call without one is refused 401.
//!
//! FIXTURES, per team, at `fixtures/vercel/<teamId>/`: `projects.json` (keyed by the
//! cursor sent: `""`, `"until=N"` or `"from=T"`), `env.json` (keyed by project id),
//! `integrations.json`, `shared-env.json`, `team.json`, `observability.json` (keyed by
//! metric, `+filter` appended when the query carries one), `files.json` (keyed by
//! deployment id) and `file-contents.json` (keyed `deployment/fileId`); Agent Runs, which
//! is asked by slug alone, at `fixtures/vercel/agent-runs/<teamSlug>.json`.
//!
//! A RESPONSE is `{"status"?, "body"?, "headers"?, "raw"?, "manifest"?}` (`raw` is a
//! non-JSON body; `manifest` a package.json, sent base64 as `{"data": ...}`), or
//! `{"sequence": [response, ...]}`, answered in turn per phase, the last one repeating.
//! A call with no fixture is answered 404 and recorded as a miss, which fails the harness.
//!
//! RECORDED for the diff: every call, with its token, method, host, path and sorted
//! query. The scan's clock is masked: Agent Runs' `from`/`to` and the query's
//! `startTime`/`endTime` are recorded as the span between them, and the query's times
//! are checked to be written as JavaScript's `toISOString` writes them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use regex::Regex;
use serde_json::{Value, json};

use crate::fake_aws::State;

const HOSTS: &[&str] = &["api.vercel.com", "vercel.com"];

/// The Vercel host a request is for, and its path and query, if it is one.
pub fn vercel_request(path_and_query: &str, headers: &HeaderMap) -> Option<(String, String)> {
    if let Some(rest) = path_and_query.strip_prefix("/__host/") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        return HOSTS.contains(&host).then(|| (host.to_string(), format!("/{path}")));
    }
    let host = headers.get(header::HOST)?.to_str().ok()?.split(':').next()?.to_string();
    HOSTS.contains(&host.as_str()).then(|| (host, path_and_query.to_string()))
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/vercel")
}

fn record(state: &State, line: String) {
    let mut recorded = state.recorded.lock().unwrap();
    let phase = recorded.phase.clone();
    recorded.calls.entry(phase).or_default().push(line);
}

fn miss(state: &State, line: String) -> Response {
    state.recorded.lock().unwrap().misses.push(line.clone());
    error(404, "not_found", &line)
}

fn error(status: u16, code: &str, message: &str) -> Response {
    respond(&json!({"status": status, "body": {"error": {"code": code, "message": message}}}))
}

/// Turn a response fixture into a response.
fn respond(spec: &Value) -> Response {
    let status = StatusCode::from_u16(spec["status"].as_u64().unwrap_or(200) as u16).unwrap_or(StatusCode::BAD_REQUEST);
    let (content_type, body) = if let Some(raw) = spec["raw"].as_str() {
        ("text/html", raw.to_string())
    } else if let Some(manifest) = spec.get("manifest") {
        let encoded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_string_pretty(manifest).unwrap());
        ("application/json; charset=utf-8", json!({"data": encoded}).to_string())
    } else {
        ("application/json; charset=utf-8", spec.get("body").unwrap_or(&json!({})).to_string())
    };
    let mut response = (status, [(header::CONTENT_TYPE, content_type)], body).into_response();
    for (k, v) in spec["headers"].as_object().into_iter().flatten() {
        if let (Ok(k), Ok(v)) = (HeaderName::try_from(k.as_str()), HeaderValue::from_str(v.as_str().unwrap_or_default())) {
            response.headers_mut().insert(k, v);
        }
    }
    response
}

/// How many times each (phase, fixture, key) has been asked, for `sequence`.
fn turn(phase: &str, file: &str, key: &str) -> usize {
    static TURNS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);
    let mut turns = TURNS.lock().unwrap();
    let n = turns.get_or_insert_with(HashMap::new).entry(format!("{phase}|{file}|{key}")).or_insert(0);
    *n += 1;
    *n - 1
}

/// A fixture's answer, by file and (for a keyed file) key.
fn answer(state: &State, file: &str, key: Option<&str>) -> Response {
    let Some(fixture) = std::fs::read_to_string(root().join(file)).ok().map(|t| serde_json::from_str::<Value>(&t).expect("fixture is not JSON"))
    else {
        return miss(state, format!("no Vercel fixture {file}"));
    };
    let spec = match key {
        None => fixture,
        Some(k) => match fixture.get(k) {
            Some(spec) => spec.clone(),
            None => return miss(state, format!("Vercel fixture {file} has no {k:?}")),
        },
    };
    let spec = match spec.get("sequence").and_then(Value::as_array) {
        Some(sequence) => {
            let phase = state.recorded.lock().unwrap().phase.clone();
            let n = turn(&phase, file, key.unwrap_or_default());
            sequence.get(n).or(sequence.last()).cloned().unwrap_or_default()
        }
        None => spec,
    };
    respond(&spec)
}

/// A JSON value with its keys sorted, so the two sides' key orders read the same.
fn sorted(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            format!("{{{}}}", keys.iter().map(|k| format!("{}:{}", Value::String((*k).clone()), sorted(&o[*k]))).collect::<Vec<_>>().join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(sorted).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

fn seconds(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().map(|t| t.timestamp())
}

pub async fn handle(state: State, method: Method, host: String, path_and_query: String, headers: HeaderMap, body: Bytes) -> Response {
    let (path, query) = path_and_query.split_once('?').unwrap_or((&path_and_query, ""));
    let all: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let mut params = all.clone();
    let get = |k: &str| all.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
    let team = get("teamId");

    // The clock is masked: a window is recorded as its span.
    let mut extra = String::new();
    if let (Some(from), Some(to)) = (get("from").and_then(|v| v.parse::<i64>().ok()), get("to").and_then(|v| v.parse::<i64>().ok())) {
        if path.ends_with("/agent-runs") {
            params.retain(|(k, _)| k != "from" && k != "to");
            extra = format!(" span={}s", to - from);
        }
    }
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if method == Method::POST {
        let js = Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.000Z$").unwrap();
        let (start, end) = (request["startTime"].as_str().unwrap_or_default(), request["endTime"].as_str().unwrap_or_default());
        let span = seconds(end).zip(seconds(start)).map_or("?".to_string(), |(e, s)| format!("{}s", e - s));
        let mut shown = request.clone();
        if let Some(o) = shown.as_object_mut() {
            o.remove("startTime");
            o.remove("endTime");
        }
        extra = format!(
            " content-type={} span={span} times-as-js={} body={}",
            headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("-"),
            js.is_match(start) && js.is_match(end),
            sorted(&shown)
        );
    }
    params.sort();
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
    record(
        &state,
        format!("vercel {} {method} {host}{path} accept={accept} ?{}{extra}", token.as_deref().unwrap_or("-"), query.join("&")),
    );

    match token.as_deref() {
        None => return error(401, "unauthorized", "No token"),
        Some("vercel-bad-token") => {
            return respond(&json!({"status": 403, "body": {"error": {"code": "forbidden", "message": "Not authorized", "invalidToken": true}}}));
        }
        Some("vercel-revoked-token") => return error(401, "unauthorized", "The token has been revoked"),
        Some(_) => {}
    }

    if host == "vercel.com" {
        if method == Method::GET && path == "/api/observability/agent-runs" {
            let Some(slug) = get("teamSlug") else { return miss(&state, "agent-runs without teamSlug".into()) };
            return answer(&state, &format!("agent-runs/{slug}.json"), None);
        }
        return miss(&state, format!("{method} {host}{path}"));
    }
    let Some(team) = team else { return miss(&state, format!("{method} {host}{path} without teamId")) };
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method.as_str(), segments.as_slice()) {
        ("GET", ["v10", "projects"]) => {
            let cursor = get("until").map(|u| format!("until={u}")).or_else(|| get("from").map(|f| format!("from={f}"))).unwrap_or_default();
            answer(&state, &format!("{team}/projects.json"), Some(&cursor))
        }
        ("GET", ["v10", "projects", id, "env"]) => answer(&state, &format!("{team}/env.json"), Some(id)),
        ("GET", ["v1", "integrations", "configurations"]) => answer(&state, &format!("{team}/integrations.json"), None),
        ("GET", ["v1", "env"]) => answer(&state, &format!("{team}/shared-env.json"), None),
        ("GET", ["v2", "teams", id]) if *id == team => answer(&state, &format!("{team}/team.json"), None),
        ("POST", ["v2", "observability", "query"]) => {
            if request["scope"]["ownerId"].as_str() != Some(team.as_str()) {
                return miss(&state, "an observability query for another team".into());
            }
            let key = format!(
                "{}{}",
                request["metric"].as_str().unwrap_or_default(),
                if request.get("filter").is_some() { "+filter" } else { "" }
            );
            answer(&state, &format!("{team}/observability.json"), Some(&key))
        }
        ("GET", ["v6", "deployments", id, "files"]) => answer(&state, &format!("{team}/files.json"), Some(id)),
        ("GET", ["v8", "deployments", id, "files", file]) => {
            answer(&state, &format!("{team}/file-contents.json"), Some(&format!("{id}/{file}")))
        }
        _ => miss(&state, format!("{method} {host}{path}")),
    }
}
