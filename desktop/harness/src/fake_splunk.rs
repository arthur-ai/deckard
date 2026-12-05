//! A fake Splunk search head: the v2 search job API the splunk_enterprise connector
//! uses (create, poll, read results, delete), served over the harness's SIEM TLS (see
//! `siem_tls`).
//!
//! FIXTURES live at `fixtures/splunk/<token>.json`, the bearer token picking the file, so
//! one config holds several scenarios, one source each:
//!
//! ```json
//! {"create":   {"status": 201, "body": {"sid": "..."}},
//!  "statuses": [{"status": 200, "body": {...}}, ...],
//!  "results":  [{"fields": [...], "results": [...]}, ...],
//!  "delete":   {"status": 200}}
//! ```
//!
//! The n-th status request is answered by `statuses[n]` (the last one repeats), so a
//! retried poll moves on. `results` are pages: a request at an offset gets the page that
//! starts there, and past the last page an empty one. Any answer may be
//! `{"status", "body"}` with a non-2xx status, or `{"status", "text"}` for a non-JSON
//! body. A token with no fixture is a miss, which fails the harness.
//!
//! RECORDED: every request, with its form or query parameters, sorted, and the token.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::fake_aws::State;

/// Status requests answered so far, per phase, token and sid.
static POLLS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/splunk")
}

fn record(state: &State, line: String) -> String {
    let mut recorded = state.recorded.lock().unwrap();
    let phase = recorded.phase.clone();
    recorded.calls.entry(phase.clone()).or_default().push(line);
    phase
}

fn answer(spec: &Value) -> Response {
    let status = StatusCode::from_u16(spec["status"].as_u64().unwrap_or(200) as u16).unwrap_or(StatusCode::OK);
    if let Some(text) = spec.get("text").and_then(Value::as_str) {
        return (status, [(header::CONTENT_TYPE, "text/html")], text.to_string()).into_response();
    }
    match spec.get("body") {
        None => status.into_response(),
        Some(body) => (status, [(header::CONTENT_TYPE, "application/json; charset=UTF-8")], body.to_string()).into_response(),
    }
}

pub async fn handle(state: State, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("-")
        .to_string();
    let mut params: BTreeMap<String, String> = form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect();
    params.extend(form_urlencoded::parse(&body).into_owned());
    let shown: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
    let path = uri.path().to_string();
    let phase = record(&state, format!("splunk {token} {method} {path} {}", shown.join(" ")));
    let Some(fixture) = std::fs::read_to_string(root().join(format!("{token}.json")))
        .ok()
        .map(|t| serde_json::from_str::<Value>(&t).expect("fixture is not JSON"))
    else {
        let line = format!("no Splunk fixture for token {token}");
        state.recorded.lock().unwrap().misses.push(line.clone());
        return (StatusCode::UNAUTHORIZED, json!({"messages": [{"type": "ERROR", "text": line}]}).to_string()).into_response();
    };
    let segments: Vec<&str> = path.trim_start_matches("/services/search/v2/jobs").split('/').filter(|s| !s.is_empty()).collect();
    match (method.as_str(), segments.as_slice()) {
        ("POST", []) => answer(&fixture["create"]),
        ("GET", [sid]) => {
            let key = format!("{phase} {token} {sid}");
            let n = {
                let mut polls = POLLS.lock().unwrap();
                let n = polls.entry(key).or_insert(0);
                *n += 1;
                *n - 1
            };
            let statuses = fixture["statuses"].as_array().cloned().unwrap_or_default();
            match statuses.get(n.min(statuses.len().saturating_sub(1))) {
                Some(s) => answer(s),
                None => answer(&json!({"status": 200, "body": {"entry": []}})),
            }
        }
        ("GET", [_, "results"]) => {
            let offset: usize = params.get("offset").and_then(|o| o.parse().ok()).unwrap_or(0);
            let mut start = 0;
            for page in fixture["results"].as_array().into_iter().flatten() {
                if page.get("status").is_some() && start == offset {
                    return answer(page);
                }
                if start == offset {
                    return answer(&json!({"status": 200, "body": page}));
                }
                start += page["results"].as_array().map_or(0, Vec::len);
            }
            answer(&json!({"status": 200, "body": {"fields": [], "results": []}}))
        }
        ("DELETE", [_]) => answer(fixture.get("delete").unwrap_or(&json!({"status": 200, "body": {}}))),
        _ => {
            let line = format!("unknown Splunk call {method} {path}");
            state.recorded.lock().unwrap().misses.push(line.clone());
            (StatusCode::NOT_FOUND, line).into_response()
        }
    }
}
