//! A fake Google that answers the calls the gcp_vertex connector makes, from fixture
//! files: the OAuth token endpoint, the Vertex AI `reasoningEngines` listing and Cloud
//! Logging's `entries:list`.
//!
//! The engine reaches it through the harness's TLS-intercepting proxy, at the real host
//! names (`us-central1-aiplatform.googleapis.com`, ...), so a request's `Host` says which
//! API it is; deckard-headless through `DECKARD_TEST_GOOGLE_ENDPOINT`, which puts the host
//! in the path (`/__host/<host>/<path>`).
//!
//! TOKENS. A JWT-bearer grant is answered with a token naming the assertion's `iss` (the
//! key's `client_email`); one from `revoked@...` is refused with `invalid_grant`, as Google
//! refuses a deleted key. A refresh-token grant (a gcloud login) gets a token too. An API
//! call without a token this server minted is refused 401.
//!
//! FIXTURES live at `fixtures/gcp/<project>/reasoningEngines.<location>.json` and
//! `fixtures/gcp/<project>/entries.json`. A file is `{"error": {"status", "body"}}`, which
//! every page answers, or `{"pages": [...]}`, one response body per page, any of which may
//! be an `{"error": ...}`; the server adds `nextPageToken` (`page-1`, ...). A call with no
//! fixture is answered 404 and recorded as a miss, which fails the harness.
//!
//! RECORDED for the diff: each listing and log read, with the identity that made it. Not
//! recorded: token grants (each side caches its token differently) and calls to anything
//! else, which are answered 404 and listed apart.

mod containers;

use std::collections::HashMap;

use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use regex::Regex;
use serde_json::{Value, json};

use crate::fake_aws::State;

const TOKEN_PREFIX: &str = "ya29.harness.";

/// The Google host a request is for, and its path and query, if it is one.
pub fn google_request(path_and_query: &str, headers: &HeaderMap) -> Option<(String, String)> {
    if let Some(rest) = path_and_query.strip_prefix("/__host/") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        return Some((host.to_string(), format!("/{path}")));
    }
    let host = headers.get(header::HOST)?.to_str().ok()?.split(':').next()?.to_string();
    (host.ends_with("googleapis.com") || host == "metadata.google.internal").then(|| (host, path_and_query.to_string()))
}

fn record(state: &State, line: String) {
    let mut recorded = state.recorded.lock().unwrap();
    let phase = recorded.phase.clone();
    recorded.calls.entry(phase).or_default().push(line);
}

fn miss(state: &State, line: String) -> Response {
    state.recorded.lock().unwrap().misses.push(line.clone());
    (StatusCode::NOT_FOUND, json!({"error": {"code": 404, "message": line, "status": "NOT_FOUND"}}).to_string()).into_response()
}

fn json_response(status: u16, body: &Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        [(header::CONTENT_TYPE, "application/json; charset=UTF-8")],
        serde_json::to_string_pretty(body).unwrap() + "\n",
    )
        .into_response()
}

pub async fn handle(state: State, method: Method, host: String, path_and_query: String, headers: HeaderMap, body: Bytes) -> Response {
    let (path, query) = path_and_query.split_once('?').unwrap_or((&path_and_query, ""));
    let query: HashMap<String, String> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    if host == "oauth2.googleapis.com" && path == "/token" && method == Method::POST {
        return token(&body);
    }
    let identity = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| t.strip_prefix(TOKEN_PREFIX))
        .map(str::to_string);
    let listing = Regex::new(r"^/v1beta1/projects/([^/]+)/locations/([^/]+)/reasoningEngines$").unwrap();
    if let Some(c) = listing.captures(path).filter(|_| method == Method::GET && host.ends_with("aiplatform.googleapis.com")) {
        let (project, location) = (c[1].to_string(), c[2].to_string());
        let token = query.get("pageToken").cloned().unwrap_or_default();
        let extra: Vec<&String> = query.keys().filter(|k| *k != "pageToken").collect();
        record(
            &state,
            format!(
                "gcp {} GET {host}{path} pageToken={token}{}",
                identity.as_deref().unwrap_or("-"),
                if extra.is_empty() { String::new() } else { format!(" other-params={extra:?}") }
            ),
        );
        let Some(_) = identity else { return unauthenticated() };
        let expected_host = if location == "global" {
            "aiplatform.googleapis.com".to_string()
        } else {
            format!("{location}-aiplatform.googleapis.com")
        };
        if host != expected_host {
            return miss(&state, format!("{host}{path}: the host is not {expected_host}"));
        }
        return answer(&state, &format!("{project}/reasoningEngines.{location}.json"), &token, "nextPageToken");
    }
    if let Some(response) = network(&state, &method, &host, path, &query, identity.as_deref(), &body) {
        return response;
    }
    if host == "logging.googleapis.com" && path == "/v2/entries:list" && method == Method::POST {
        let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        // The window's start is the scan's clock: masked.
        let filter = Regex::new(r#"timestamp>="[^"]*""#)
            .unwrap()
            .replace(request["filter"].as_str().unwrap_or_default(), r#"timestamp>="<masked>""#)
            .into_owned();
        let token = request["pageToken"].as_str().unwrap_or_default().to_string();
        record(
            &state,
            format!(
                "gcp {} POST {host}{path} resourceNames={} orderBy={} pageSize={} pageToken={token} filter={filter}",
                identity.as_deref().unwrap_or("-"),
                request["resourceNames"],
                request["orderBy"],
                request["pageSize"],
            ),
        );
        let Some(_) = identity else { return unauthenticated() };
        let project = request["resourceNames"][0].as_str().unwrap_or_default().trim_start_matches("projects/").to_string();
        return answer(&state, &format!("{project}/entries.json"), &token, "nextPageToken");
    }
    if let Some(response) = containers::handle(&state, &method, &host, path, &query, identity.as_deref()) {
        return response;
    }
    if (host == "compute.googleapis.com" || host == "cloudresourcemanager.googleapis.com") && method == Method::GET {
        return compute(&state, &host, path, &query, identity.as_deref());
    }
    // Anything else (the metadata server, a credential's region lookup): not Google here.
    {
        let mut recorded = state.recorded.lock().unwrap();
        let phase = recorded.phase.clone();
        recorded.other.entry(phase).or_default().push(format!("{method} {host}{path}"));
    }
    (StatusCode::NOT_FOUND, "not served by the fake Google").into_response()
}

/// Compute Engine and Resource Manager, for gcp_compute_engine. Fixtures, under
/// `fixtures/gcp/`: `<project>/compute.aggregatedInstances.json` (paged),
/// `<project>/compute.project.json`, `<project>/compute.guestAttributes.<zone>.<vm>.json`,
/// and `resourcemanager/<parent, '/' as '-'>.<projects|folders>.json` (paged). Each call
/// is logged with its query, sorted, page token apart.
fn compute(state: &State, host: &str, path: &str, query: &HashMap<String, String>, identity: Option<&str>) -> Response {
    let token = query.get("pageToken").cloned().unwrap_or_default();
    let mut params: Vec<String> =
        query.iter().filter(|(k, _)| *k != "pageToken").map(|(k, v)| format!("{k}={v}")).collect();
    params.sort();
    record(
        state,
        format!("gcp {} GET {host}{path} {} pageToken={token}", identity.unwrap_or("-"), params.join("&")),
    );
    if identity.is_none() {
        return unauthenticated();
    }
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let file = match (host, segments.as_slice()) {
        ("cloudresourcemanager.googleapis.com", ["v3", kind @ ("projects" | "folders")]) => {
            let parent = query.get("parent").cloned().unwrap_or_default().replace('/', "-");
            format!("resourcemanager/{parent}.{kind}.json")
        }
        ("compute.googleapis.com", ["compute", "v1", "projects", project, "aggregated", "instances"]) => {
            format!("{project}/compute.aggregatedInstances.json")
        }
        ("compute.googleapis.com", ["compute", "v1", "projects", project]) => format!("{project}/compute.project.json"),
        ("compute.googleapis.com", ["compute", "v1", "projects", project, "zones", zone, "instances", vm, "getGuestAttributes"]) => {
            format!("{project}/compute.guestAttributes.{zone}.{vm}.json")
        }
        _ => return miss(state, format!("{host}{path}: not a call the fake Google serves")),
    };
    answer(state, &file, &token, "nextPageToken")
}

fn unauthenticated() -> Response {
    json_response(
        401,
        &json!({"error": {"code": 401, "message": "Request had invalid authentication credentials.", "status": "UNAUTHENTICATED"}}),
    )
}

/// The OAuth token endpoint.
fn token(body: &[u8]) -> Response {
    let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
    let email = match form.get("grant_type").map(String::as_str) {
        Some("urn:ietf:params:oauth:grant-type:jwt-bearer") => {
            let claims = form
                .get("assertion")
                .and_then(|jwt| jwt.split('.').nth(1))
                .and_then(|c| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(c).ok())
                .and_then(|c| serde_json::from_slice::<Value>(&c).ok());
            match claims.as_ref().and_then(|c| c["iss"].as_str()) {
                Some(email) => email.to_string(),
                None => return json_response(400, &json!({"error": "invalid_request", "error_description": "No assertion."})),
            }
        }
        Some("refresh_token") => "user@gcloud".to_string(),
        _ => return json_response(400, &json!({"error": "unsupported_grant_type", "error_description": "Invalid grant_type."})),
    };
    if email.starts_with("revoked@") {
        return json_response(400, &json!({"error": "invalid_grant", "error_description": "Invalid JWT Signature."}));
    }
    json_response(200, &json!({"access_token": format!("{TOKEN_PREFIX}{email}"), "expires_in": 3599, "token_type": "Bearer"}))
}

/// A fixture's page, or its error.
fn answer(state: &State, file: &str, token: &str, token_key: &str) -> Response {
    let roots = state.roots.read().unwrap().gcp.clone();
    let Some(fixture) = roots
        .iter()
        .find_map(|root| std::fs::read_to_string(root.join(file)).ok())
        .map(|t| serde_json::from_str::<Value>(&t).expect("fixture is not JSON"))
    else {
        return miss(state, format!("no Google fixture {file}"));
    };
    if let Some(e) = fixture.get("error") {
        return json_response(e["status"].as_u64().unwrap_or(400) as u16, &e["body"]);
    }
    let pages = fixture["pages"].as_array().cloned().unwrap_or_default();
    let page_no: usize = token.strip_prefix("page-").and_then(|n| n.parse().ok()).unwrap_or(0);
    let Some(page) = pages.get(page_no) else { return miss(state, format!("{file} has no page {page_no}")) };
    if let Some(e) = page.get("error") {
        return json_response(e["status"].as_u64().unwrap_or(400) as u16, &e["body"]);
    }
    let mut body = page.clone();
    if page_no + 1 < pages.len() {
        body[token_key] = json!(format!("page-{}", page_no + 1));
    }
    // A GKE cluster's endpoint and CA are the fake Kubernetes'.
    let filled = crate::fake_k8s::fill(serde_json::to_string(&body).unwrap());
    json_response(200, &serde_json::from_str(&filled).unwrap())
}

/// The gcp_network connector's reads: Cloud DNS and serverless flow logs, from
/// `fixtures/gcp/<project>/entries.dns.json` and `entries.flows.json` (by the filter's
/// log name), and the project's Cloud Run jobs, from `<project>/runJobs.<region>.json`.
/// None for any other request.
fn network(
    state: &State,
    method: &Method,
    host: &str,
    path: &str,
    query: &HashMap<String, String>,
    identity: Option<&str>,
    body: &[u8],
) -> Option<Response> {
    if host == "logging.googleapis.com" && path == "/v2/entries:list" && method == Method::POST {
        let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let filter = request["filter"].as_str().unwrap_or_default();
        let log = if filter.contains("dns.googleapis.com%2Fdns_queries") {
            "dns"
        } else if filter.contains("compute.googleapis.com%2Fvpc_flows") {
            "flows"
        } else {
            return None;
        };
        let masked = Regex::new(r#"timestamp>="[^"]*""#).unwrap().replace(filter, r#"timestamp>="<masked>""#).into_owned();
        // The window's start, in hours before now: the lookback.
        let since = Regex::new(r#"timestamp>="([^"]*)""#)
            .unwrap()
            .captures(filter)
            .and_then(|c| hours_ago(&c[1]))
            .unwrap_or_else(|| "-".into());
        let token = request["pageToken"].as_str().unwrap_or_default().to_string();
        record(
            state,
            format!(
                "gcp {} POST {host}{path} resourceNames={} orderBy={} pageSize={} pageToken={token} since={since} filter={masked}",
                identity.unwrap_or("-"),
                request["resourceNames"],
                request["orderBy"],
                request["pageSize"],
            ),
        );
        if identity.is_none() {
            return Some(unauthenticated());
        }
        let project = request["resourceNames"][0].as_str().unwrap_or_default().trim_start_matches("projects/").to_string();
        return Some(answer(state, &format!("{project}/entries.{log}.json"), &token, "nextPageToken"));
    }
    let jobs = Regex::new(r"^/v2/projects/([^/]+)/locations/([^/]+)/jobs$").unwrap();
    // Cloud Run jobs are the containers scenarios' too: answer only where this scenario has
    // the network fixture, and leave the rest to `containers`.
    let has_fixture = |file: &str| state.roots.read().unwrap().gcp.iter().any(|root| root.join(file).is_file());
    if let Some(c) = jobs
        .captures(path)
        .filter(|c| host == "run.googleapis.com" && method == Method::GET && has_fixture(&format!("{}/runJobs.{}.json", &c[1], &c[2])))
    {
        let mut params: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        params.sort();
        record(state, format!("gcp {} GET {host}{path} {}", identity.unwrap_or("-"), params.join(" ")));
        if identity.is_none() {
            return Some(unauthenticated());
        }
        let token = query.get("pageToken").cloned().unwrap_or_default();
        return Some(answer(state, &format!("{}/runJobs.{}.json", &c[1], &c[2]), &token, "nextPageToken"));
    }
    None
}

/// How many hours before now an RFC 3339 time is, rounded: the scan's lookback.
fn hours_ago(text: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    let hours = (chrono::Utc::now() - t.to_utc()).num_seconds() as f64 / 3600.0;
    Some(format!("{}h", hours.round()))
}
