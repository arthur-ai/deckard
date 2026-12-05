//! A fake AWS that answers the calls the aws_bedrock connector makes, from fixture files.
//!
//! Both implementations reach it through `AWS_ENDPOINT_URL`, so every service arrives at
//! the same host. A request is routed by what signed it: the SigV4 credential scope names
//! the access key, the region and the signing service (`bedrock` for bedrock-agent,
//! `bedrock-agentcore`, `cloudtrail`, `sts`). The access key picks a fixture set, so one
//! config file can hold several scenarios, one source each.
//!
//! FIXTURES live at `fixtures/aws/<access key>/<region>/<Operation>.json`, or
//! `fixtures/aws/<access key>/<Operation>.json` for any region. `ListGatewayTargets` adds the
//! gateway: `ListGatewayTargets.<gateway id>.json`. A file is either
//! `{"error": {"status", "code", "message"}}`, which every page answers, or
//! `{"pages": [...]}`, one response body per page, any of which may be an `{"error": ...}`.
//! The server adds the page token itself (`page-1`, `page-2`, ...).
//!
//! EACH PROTOCOL ANSWERS IN ITS OWN SHAPE: REST-JSON errors in `x-amzn-ErrorType`, JSON
//! 1.1 errors in `__type`, and STS in query-protocol XML. A request with no fixture is
//! answered with a non-retryable `FixtureMissing` and recorded, and the harness fails on
//! any: a missing fixture would otherwise read as a refused part in both
//! implementations and pass.

mod containers;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};

use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Recorded {
    /// The implementation being run, set by the harness: every call is logged under it.
    pub phase: String,
    /// `phase -> calls`, each `akid service region operation page`.
    pub calls: HashMap<String, Vec<String>>,
    pub misses: Vec<String>,
    /// `phase -> events` the receiver took.
    pub events: HashMap<String, Vec<Value>>,
    /// `phase -> calls` to hosts the fakes don't serve, answered 404, not compared.
    pub other: HashMap<String, Vec<String>>,
}

/// Where fixtures are read from, first match wins: a serve-mode state overlays the one
/// before it.
#[derive(Clone, Default)]
pub struct Roots {
    pub aws: Vec<PathBuf>,
    pub gcp: Vec<PathBuf>,
}

#[derive(Clone)]
pub struct State {
    pub roots: Arc<RwLock<Roots>>,
    pub recorded: Arc<Mutex<Recorded>>,
}

enum Protocol {
    RestJson,
    Json11,
    Query,
    /// ECS: JSON 1.1 paged by `nextToken`, not CloudTrail's `NextToken`.
    Json11Lower,
    /// EC2's own query protocol: XML in EC2's shape, errors in `<Response><Errors>`.
    Ec2,
}

struct Call {
    akid: String,
    region: String,
    service: String,
    operation: String,
    /// Which fixture file: the operation, plus the gateway for its targets.
    fixture: String,
    page: usize,
    protocol: Protocol,
    /// What a describe call asked for, recorded beside the call (see `containers`).
    detail: String,
    /// The request's JSON body, or its form for a query protocol, for `containers`.
    request: Value,
}

pub async fn handle(
    axum::extract::State(state): axum::extract::State<State>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let call = match identify(&method, &uri, &headers, &body) {
        Ok(call) => call,
        Err(why) => {
            let line = format!("{method} {uri}: {why}");
            state.recorded.lock().unwrap().misses.push(line.clone());
            return (StatusCode::BAD_REQUEST, line).into_response();
        }
    };
    {
        let mut recorded = state.recorded.lock().unwrap();
        let phase = recorded.phase.clone();
        recorded.calls.entry(phase).or_default().push(format!(
            "{} {} {} {} page={}{}",
            call.akid, call.service, call.region, call.fixture, call.page,
            if call.detail.is_empty() { String::new() } else { format!(" {}", call.detail) }
        ));
    }
    let Some(fixture) = load(&state, &call) else {
        let line = format!(
            "no fixture for {} {} {} {}",
            call.akid, call.service, call.region, call.fixture
        );
        state.recorded.lock().unwrap().misses.push(line.clone());
        return error(&call.protocol, 400, "FixtureMissing", &line);
    };
    if let Some(e) = fixture.get("error") {
        return fixture_error(&call.protocol, e);
    }
    let pages = fixture["pages"].as_array().cloned().unwrap_or_default();
    let Some(page) = pages.get(call.page) else {
        let line = format!("{} has no page {}", call.fixture, call.page);
        state.recorded.lock().unwrap().misses.push(line.clone());
        return error(&call.protocol, 400, "FixtureMissing", &line);
    };
    let page = &match containers::select(&call, page) {
        Ok(page) => page,
        Err(line) => {
            state.recorded.lock().unwrap().misses.push(line.clone());
            return error(&call.protocol, 400, "FixtureMissing", &line);
        }
    };
    if let Some(e) = page.get("error") {
        return fixture_error(&call.protocol, e);
    }
    let more = call.page + 1 < pages.len();
    let token = more.then(|| format!("page-{}", call.page + 1));
    if let Some(response) = containers::respond(&call, page) {
        return response;
    }
    match call.protocol {
        Protocol::Query => sts_response(&call.operation, page),
        Protocol::Ec2 => error(&call.protocol, 400, "FixtureMissing", "no EC2 response for this call"),
        Protocol::RestJson | Protocol::Json11 | Protocol::Json11Lower => {
            let mut body = page.clone();
            if let (Some(token), Some(map)) = (token, body.as_object_mut()) {
                let key = if matches!(call.protocol, Protocol::Json11) {
                    "NextToken"
                } else {
                    "nextToken"
                };
                map.insert(key.into(), Value::String(token));
            }
            let content_type = if matches!(call.protocol, Protocol::Json11 | Protocol::Json11Lower) {
                "application/x-amz-json-1.1"
            } else {
                "application/json"
            };
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, content_type)],
                crate::fake_k8s::fill(body.to_string()),
            )
                .into_response()
        }
    }
}

fn identify(method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> Result<Call, String> {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or("unsigned request")?;
    let scope = auth
        .split("Credential=")
        .nth(1)
        .and_then(|rest| rest.split([',', ' ']).next())
        .ok_or("no credential scope")?;
    let parts: Vec<&str> = scope.split('/').collect();
    let [akid, _date, region, service, ..] = parts.as_slice() else {
        return Err(format!("unreadable credential scope {scope}"));
    };
    let path = uri.path();
    let query: HashMap<String, String> = form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
        .into_owned()
        .collect();
    let json_body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let page_of = |token: Option<&str>| -> usize {
        token
            .and_then(|t| t.strip_prefix("page-"))
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    let (operation, fixture, page, protocol) = match *service {
        "sts" => {
            let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
            let action = form.get("Action").cloned().ok_or("STS request with no Action")?;
            (action.clone(), action, 0, Protocol::Query)
        }
        "bedrock" if method == Method::POST && path == "/agents/" => (
            "ListAgents".into(),
            "ListAgents".into(),
            page_of(json_body["nextToken"].as_str()),
            Protocol::RestJson,
        ),
        "bedrock-agentcore" => {
            let page = page_of(query.get("nextToken").map(String::as_str));
            let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
            match (method.as_str(), segments.as_slice()) {
                ("POST", ["runtimes"]) => (
                    "ListAgentRuntimes".into(),
                    "ListAgentRuntimes".into(),
                    page,
                    Protocol::RestJson,
                ),
                ("GET", ["gateways"]) => ("ListGateways".into(), "ListGateways".into(), page, Protocol::RestJson),
                ("GET", ["gateways", gateway, "targets"]) => (
                    "ListGatewayTargets".into(),
                    format!("ListGatewayTargets.{gateway}"),
                    page,
                    Protocol::RestJson,
                ),
                _ => return Err(format!("unknown bedrock-agentcore call {method} {path}")),
            }
        }
        "cloudtrail" => {
            let target = headers
                .get("x-amz-target")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let operation = target.rsplit('.').next().unwrap_or("").to_string();
            if operation.is_empty() {
                return Err("CloudTrail request with no X-Amz-Target".into());
            }
            (
                operation.clone(),
                operation,
                page_of(json_body["NextToken"].as_str()),
                Protocol::Json11,
            )
        }
        "ecs" | "eks" | "ec2" | "iam" => {
            let (operation, fixture, page, protocol, detail, request) =
                containers::identify(service, method, path, &query, headers, body)?;
            return Ok(Call {
                akid: akid.to_string(),
                region: region.to_string(),
                service: service.to_string(),
                operation,
                fixture,
                page,
                protocol,
                detail,
                request,
            });
        }
        other => return Err(format!("unknown service {other} {method} {path}")),
    };
    Ok(Call {
        akid: akid.to_string(),
        region: region.to_string(),
        service: service.to_string(),
        operation,
        fixture,
        page,
        protocol,
        detail: String::new(),
        request: Value::Null,
    })
}

fn load(state: &State, call: &Call) -> Option<Value> {
    let file = format!("{}.json", call.fixture);
    let roots = state.roots.read().unwrap().aws.clone();
    roots
        .iter()
        .flat_map(|root| {
            let base = root.join(&call.akid);
            [base.join(&call.region).join(&file), base.join(&file)]
        })
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|text| serde_json::from_str(&text).expect("fixture is not JSON"))
}

fn fixture_error(protocol: &Protocol, e: &Value) -> Response {
    error(
        protocol,
        e["status"].as_u64().unwrap_or(400) as u16,
        e["code"].as_str().unwrap_or("UnknownError"),
        e["message"].as_str().unwrap_or(""),
    )
}

fn error(protocol: &Protocol, status: u16, code: &str, message: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
    match protocol {
        Protocol::RestJson => {
            let mut response = (
                status,
                [(header::CONTENT_TYPE, "application/json")],
                json!({"message": message}).to_string(),
            )
                .into_response();
            response
                .headers_mut()
                .insert("x-amzn-ErrorType", HeaderValue::from_str(code).unwrap());
            response
        }
        Protocol::Json11 | Protocol::Json11Lower => (
            status,
            [(header::CONTENT_TYPE, "application/x-amz-json-1.1")],
            json!({"__type": code, "message": message}).to_string(),
        )
            .into_response(),
        Protocol::Ec2 => (
            status,
            [(header::CONTENT_TYPE, "text/xml")],
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Errors><Error><Code>{}</Code>\
                 <Message>{}</Message></Error></Errors>\
                 <RequestID>00000000-0000-0000-0000-000000000000</RequestID></Response>",
                xml(code),
                xml(message)
            ),
        )
            .into_response(),
        Protocol::Query => (
            status,
            [(header::CONTENT_TYPE, "text/xml")],
            format!(
                "<ErrorResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><Error>\
                 <Type>Sender</Type><Code>{}</Code><Message>{}</Message></Error>\
                 <RequestId>00000000-0000-0000-0000-000000000000</RequestId></ErrorResponse>",
                xml(code),
                xml(message)
            ),
        )
            .into_response(),
    }
}

fn sts_response(operation: &str, page: &Value) -> Response {
    let fields: String = page
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| format!("<{k}>{}</{k}>", xml(v.as_str().unwrap_or_default())))
                .collect()
        })
        .unwrap_or_default();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/xml")],
        format!(
            "<{operation}Response xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\">\
             <{operation}Result>{fields}</{operation}Result>\
             <ResponseMetadata><RequestId>00000000-0000-0000-0000-000000000000</RequestId>\
             </ResponseMetadata></{operation}Response>"
        ),
    )
        .into_response()
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
