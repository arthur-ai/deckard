//! A fake Elasticsearch: the ES|QL query API (`POST /_query`) the elastic_security
//! connector uses, served over the harness's SIEM TLS (see `siem_tls`).
//!
//! FIXTURES live at `fixtures/elastic/<api key>.json`, the `ApiKey` header picking the
//! file: `{"queries": {"<ES|QL text>": answer}}`, where an answer is `{"status",
//! "headers"?, "body"}` (JSON) or `{"status", "headers"?, "text"}`. A key or query with
//! no fixture is a miss, which fails the harness.
//!
//! RECORDED: each query, with the key, the URL's parameters and the request's `filter`.

use std::path::PathBuf;

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::fake_aws::State;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/elastic")
}

fn miss(state: &State, line: String) -> Response {
    state.recorded.lock().unwrap().misses.push(line.clone());
    (StatusCode::NOT_FOUND, json!({"error": {"type": "harness_miss", "reason": line}, "status": 404}).to_string())
        .into_response()
}

pub async fn handle(state: State, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("ApiKey "))
        .unwrap_or("-")
        .to_string();
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let query = request["query"].as_str().unwrap_or_default().to_string();
    {
        let mut recorded = state.recorded.lock().unwrap();
        let phase = recorded.phase.clone();
        recorded.calls.entry(phase).or_default().push(format!(
            "elastic {key} {method} {} {} query={query:?} filter={} content-type={:?}",
            uri.path(),
            uri.query().unwrap_or(""),
            request.get("filter").map_or("-".to_string(), Value::to_string),
            headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("-"),
        ));
    }
    if method != Method::POST || uri.path() != "/_query" {
        return miss(&state, format!("unknown Elasticsearch call {method} {}", uri.path()));
    }
    let Some(fixture) = std::fs::read_to_string(root().join(format!("{key}.json")))
        .ok()
        .map(|t| serde_json::from_str::<Value>(&t).expect("fixture is not JSON"))
    else {
        return miss(&state, format!("no Elasticsearch fixture for key {key}"));
    };
    let Some(spec) = fixture["queries"].get(&query) else {
        return miss(&state, format!("no Elasticsearch fixture for key {key} and query {query:?}"));
    };
    let status = StatusCode::from_u16(spec["status"].as_u64().unwrap_or(200) as u16).unwrap_or(StatusCode::OK);
    let mut response = match spec.get("text").and_then(Value::as_str) {
        Some(text) => (status, [(header::CONTENT_TYPE, "text/html")], text.to_string()).into_response(),
        None => (status, [(header::CONTENT_TYPE, "application/json")], spec["body"].to_string()).into_response(),
    };
    for (name, value) in spec.get("headers").and_then(Value::as_object).into_iter().flatten() {
        let values: Vec<&str> = match value {
            Value::Array(v) => v.iter().filter_map(Value::as_str).collect(),
            other => other.as_str().into_iter().collect(),
        };
        for v in values {
            response.headers_mut().append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
    }
    response
}
