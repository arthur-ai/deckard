//! A fake Jamf Pro that answers the calls the jamf_pro connector makes, from fixture
//! files: the client-credentials token, the computer groups, and the computer inventory.
//!
//! A tenant is a host under `jamfcloud.com`. The engine reaches it through the harness's
//! TLS-intercepting proxy (its certificate covers `*.jamfcloud.com`); deckard-headless
//! through `DECKARD_TEST_GOOGLE_ENDPOINT`, whose `/__host/<host>/<path>` form is not
//! Google's alone.
//!
//! FIXTURES live at `fixtures/jamf/<tenant>/`: `clients.json` (client id to secret; any
//! other pair is refused 401), `groups.json` (the groups listing, or `{"error": status}`)
//! and `computers.json` (`{"computers": [...]}`, every inventory record). The inventory
//! is served as Jamf serves it: the `filter` applied (`id=gt=N`, and the report-date
//! keyset), sorted by `sort`, cut to `page-size`, so a client's paging is exercised for
//! real rather than replayed.
//!
//! RECORDED for the diff: every call with its parameters in the order sent, the first
//! keyset page's start (the scan's clock less its lookback) masked.

use std::{cmp::Ordering, collections::HashMap, path::Path};

use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use regex::Regex;
use serde_json::{Value, json};

use crate::fake_aws::State;

const TOKEN_PREFIX: &str = "jamf-harness.";

/// The Jamf host a request is for, and its path and query, if it is one.
pub fn jamf_request(path_and_query: &str, headers: &HeaderMap) -> Option<(String, String)> {
    if let Some(rest) = path_and_query.strip_prefix("/__host/") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        return host.ends_with(".jamfcloud.com").then(|| (host.to_string(), format!("/{path}")));
    }
    let host = headers.get(header::HOST)?.to_str().ok()?.split(':').next()?.to_string();
    host.ends_with(".jamfcloud.com").then(|| (host, path_and_query.to_string()))
}

fn record(state: &State, line: String) {
    let mut recorded = state.recorded.lock().unwrap();
    let phase = recorded.phase.clone();
    recorded.calls.entry(phase).or_default().push(line);
}

fn fixture(tenant: &str, name: &str) -> Option<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/jamf").join(tenant).join(name);
    std::fs::read_to_string(path).ok().map(|t| serde_json::from_str(&t).expect("fixture is not JSON"))
}

fn json_response(status: u16, body: &Value) -> Response {
    (StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

fn miss(state: &State, line: String) -> Response {
    state.recorded.lock().unwrap().misses.push(line.clone());
    json_response(404, &json!({"httpStatus": 404, "errors": [{"code": "NOT_FOUND", "description": line}]}))
}

pub async fn handle(state: State, method: Method, host: String, path_and_query: String, headers: HeaderMap, body: Bytes) -> Response {
    let tenant = host.split('.').next().unwrap_or_default().to_string();
    let (path, query) = path_and_query.split_once('?').unwrap_or((&path_and_query, ""));
    let params: Vec<(String, String)> = form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let Some(clients) = fixture(&tenant, "clients.json") else {
        return miss(&state, format!("no Jamf tenant {tenant}"));
    };
    if method == Method::POST && path == "/api/oauth/token" {
        let form: HashMap<String, String> = form_urlencoded::parse(&body).into_owned().collect();
        let id = form.get("client_id").cloned().unwrap_or_default();
        record(
            &state,
            format!("jamf {host} POST {path} grant_type={} client_id={id}", form.get("grant_type").cloned().unwrap_or_default()),
        );
        if clients[&id].as_str() != form.get("client_secret").map(String::as_str) || id.is_empty() {
            return json_response(401, &json!({"error": "invalid_client"}));
        }
        return json_response(200, &json!({"access_token": format!("{TOKEN_PREFIX}{id}"), "token_type": "Bearer", "expires_in": 1199}));
    }
    let mask = Regex::new(r#"^general\.reportDate=gt="[^"]*"$"#).unwrap();
    let shown: Vec<String> = params
        .iter()
        .map(|(k, v)| if k == "filter" && mask.is_match(v) { format!("{k}=general.reportDate=gt=\"<since>\"") } else { format!("{k}={v}") })
        .collect();
    record(&state, format!("jamf {host} {method} {path} {}", shown.join("&")));
    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| t.strip_prefix(TOKEN_PREFIX))
        .is_some_and(|id| clients.get(id).is_some());
    if !authorized {
        return json_response(401, &json!({"httpStatus": 401, "errors": [{"code": "INVALID_TOKEN"}]}));
    }
    match (method, path) {
        (Method::GET, "/api/v1/computer-groups") => match fixture(&tenant, "groups.json") {
            Some(Value::Object(e)) if e.contains_key("error") => {
                let status = e["error"].as_u64().unwrap_or(403) as u16;
                json_response(status, &json!({"httpStatus": status, "errors": [{"code": "PRIVILEGE_REQUIRED"}]}))
            }
            Some(groups) => json_response(200, &groups),
            None => miss(&state, format!("no groups.json for {tenant}")),
        },
        (Method::GET, "/api/v1/computers-inventory") => {
            let Some(all) = fixture(&tenant, "computers.json") else { return miss(&state, format!("no computers.json for {tenant}")) };
            let get = |k: &str| params.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
            inventory(all["computers"].as_array().cloned().unwrap_or_default(), get("filter"), get("sort"), get("page-size"))
        }
        _ => miss(&state, format!("{host}{path}: not a call the fake Jamf serves")),
    }
}

/// A report date's order: to the second, then its fraction, as Jamf compares dates.
fn date_key(date: &str) -> (String, u32) {
    let trimmed = date.trim_end_matches('Z');
    let (whole, fraction) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    let millis = format!("{fraction:0<3}").chars().take(3).collect::<String>().parse().unwrap_or(0);
    (whole.to_string(), millis)
}

fn id_of(c: &Value) -> u64 {
    c["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0)
}

fn date_of(c: &Value) -> (String, u32) {
    date_key(c["general"]["reportDate"].as_str().unwrap_or_default())
}

/// The inventory endpoint: filter, sort, one page.
fn inventory(mut all: Vec<Value>, filter: Option<&str>, sort: Option<&str>, page_size: Option<&str>) -> Response {
    let by_id = Regex::new(r"^id=gt=(\d+)$").unwrap();
    let since = Regex::new(r#"^general\.reportDate=gt="([^"]*)"$"#).unwrap();
    let keyset = Regex::new(r#"^general\.reportDate=gt="([^"]*)",\(general\.reportDate=="([^"]*)";id=gt=(\d+)\)$"#).unwrap();
    match filter {
        None => {}
        Some(f) if by_id.is_match(f) => {
            let after: u64 = by_id.captures(f).unwrap()[1].parse().unwrap();
            all.retain(|c| id_of(c) > after);
        }
        Some(f) if since.is_match(f) => {
            let start = date_key(&since.captures(f).unwrap()[1]);
            all.retain(|c| date_of(c) > start);
        }
        Some(f) if keyset.is_match(f) => {
            let c = keyset.captures(f).unwrap();
            let (after, same, id): ((String, u32), (String, u32), u64) = (date_key(&c[1]), date_key(&c[2]), c[3].parse().unwrap());
            all.retain(|x| date_of(x) > after || (date_of(x) == same && id_of(x) > id));
        }
        Some(other) => {
            return json_response(400, &json!({"httpStatus": 400, "errors": [{"code": "INVALID_FILTER", "description": other}]}));
        }
    }
    match sort {
        Some("id:asc") => all.sort_by_key(id_of),
        Some("general.reportDate:asc,id:asc") => {
            all.sort_by(|a, b| match date_of(a).cmp(&date_of(b)) {
                Ordering::Equal => id_of(a).cmp(&id_of(b)),
                other => other,
            })
        }
        other => return json_response(400, &json!({"httpStatus": 400, "errors": [{"code": "INVALID_SORT", "description": other}]})),
    }
    let total = all.len();
    let size: usize = page_size.and_then(|s| s.parse().ok()).unwrap_or(100);
    all.truncate(size);
    json_response(200, &json!({"totalCount": total, "results": all}))
}
