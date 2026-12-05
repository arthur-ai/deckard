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
//! 1.1 errors in `__type`, and STS in query-protocol XML.
//!
//! FOR aws_ec2: EC2 (its own query protocol: a fixture page is written with the XML's
//! element names, a list as an array, and is answered as XML with `<item>` members),
//! SSM and Organizations (JSON 1.1). `ListInventoryEntries` adds the instance:
//! `ListInventoryEntries.<instance id>.json`. STS `AssumeRole` reads
//! `AssumeRole.<account>.json` under the calling key, whose page names the
//! `AccessKeyId` the role's credentials get, so the member account's calls are answered
//! from that key's fixtures. These calls are logged with their parameters (page tokens
//! left out), so a request that differs is a difference. A request with no fixture is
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
    /// CloudWatch Logs: JSON 1.1, its page token spelled `nextToken`.
    LogsJson,
    Ec2Query,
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
    /// What else the call line shows: a request's parameters where the call is one that logs
    /// them (CloudWatch Logs' window, an AssumeRole's role, EC2/SSM/Organizations filters).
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
            call.akid,
            call.service,
            call.region,
            call.fixture,
            call.page,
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
        // The fleet scenarios' pages name only the key; the network scenarios' carry the
        // whole `Credentials` structure, which the generic query rendering nests.
        Protocol::Query if call.operation == "AssumeRole" && page.get("Credentials").is_none() => assume_role_response(page),
        Protocol::Query => sts_response(&call.operation, page),
        Protocol::Ec2Query => ec2_response(&call.operation, page, token.as_deref()),
        Protocol::Ec2 => error(&call.protocol, 400, "FixtureMissing", "no EC2 response for this call"),
        Protocol::RestJson | Protocol::Json11 | Protocol::LogsJson | Protocol::Json11Lower => {
            let mut body = page.clone();
            if let (Some(token), Some(map)) = (token, body.as_object_mut()) {
                let key = if matches!(call.protocol, Protocol::Json11) {
                    "NextToken"
                } else {
                    "nextToken"
                };
                map.insert(key.into(), Value::String(token));
            }
            let content_type = if matches!(call.protocol, Protocol::Json11 | Protocol::LogsJson | Protocol::Json11Lower) {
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
    let mut detail = String::new();
    let (operation, fixture, page, protocol) = match *service {
        "sts" => {
            let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
            let action = form.get("Action").cloned().ok_or("STS request with no Action")?;
            if action == "AssumeRole" {
                let arn = form.get("RoleArn").cloned().unwrap_or_default();
                let account = arn.split(':').nth(4).unwrap_or_default().to_string();
                detail = form_detail(body, &["Action", "Version"]);
                (action.clone(), format!("{action}.{account}"), 0, Protocol::Query)
            } else {
                (action.clone(), action, 0, Protocol::Query)
            }
        }
        // The containers scenarios' EC2 calls are answered by `containers`.
        "ec2" if !akid.starts_with("AKIACONTAINERS") => {
            let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
            let action = form.get("Action").cloned().ok_or("EC2 request with no Action")?;
            detail = form_detail(body, &["Action", "Version", "NextToken"]);
            (action.clone(), action, page_of(form.get("NextToken").map(String::as_str)), Protocol::Ec2Query)
        }
        "ssm" | "organizations" => {
            let target = headers.get("x-amz-target").and_then(|v| v.to_str().ok()).unwrap_or("");
            let operation = target.rsplit('.').next().unwrap_or("").to_string();
            if operation.is_empty() {
                return Err(format!("{service} request with no X-Amz-Target"));
            }
            let mut params = json_body.clone();
            if let Some(map) = params.as_object_mut() {
                map.remove("NextToken");
            }
            detail = canonical(&params);
            let fixture = match operation.as_str() {
                "ListInventoryEntries" => format!("{operation}.{}", json_body["InstanceId"].as_str().unwrap_or_default()),
                _ => operation.clone(),
            };
            (operation, fixture, page_of(json_body["NextToken"].as_str()), Protocol::Json11)
        }
        "logs" => {
            let target = headers.get("x-amz-target").and_then(|v| v.to_str().ok()).unwrap_or("");
            let operation = target.rsplit('.').next().unwrap_or("").to_string();
            let group = json_body["logGroupIdentifier"].as_str().unwrap_or("-");
            // The window's ends are the scan's clock: its length is compared.
            let (start, end) = (json_body["startTime"].as_i64(), json_body["endTime"].as_i64());
            let window = match (start, end) {
                (Some(0), Some(_)) => "all".to_string(),
                (Some(s), Some(e)) => format!("{}h", (e - s) as f64 / 3_600_000.0),
                _ => "-".to_string(),
            };
            let mut keys: Vec<&String> = json_body.as_object().map(|m| m.keys().collect()).unwrap_or_default();
            keys.sort();
            detail = format!("group={group} window={window} limit={} keys={keys:?}", json_body["limit"]);
            (
                operation.clone(),
                format!("{operation}.{}", group.replace(['/', ':'], "_")),
                page_of(json_body["nextToken"].as_str()),
                Protocol::LogsJson,
            )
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
        detail,
        request: Value::Null,
    })
}

/// A query-protocol body's parameters, sorted, without `skip`.
fn form_detail(body: &[u8], skip: &[&str]) -> String {
    let mut pairs: Vec<(String, String)> =
        form_urlencoded::parse(body).into_owned().filter(|(k, _)| !skip.contains(&k.as_str())).collect();
    pairs.sort();
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// A JSON value with every object's keys sorted, on one line.
fn canonical(value: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&map[k]))).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(value).to_string()
}

/// EC2's query-protocol XML for one fixture page: an array's members are `<item>`s.
fn ec2_response(operation: &str, page: &Value, token: Option<&str>) -> Response {
    fn element(name: &str, value: &Value, out: &mut String) {
        out.push_str(&format!("<{name}>"));
        match value {
            Value::Array(items) => {
                for item in items {
                    element("item", item, out);
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    element(k, v, out);
                }
            }
            Value::String(s) => out.push_str(&xml(s)),
            Value::Null => {}
            other => out.push_str(&other.to_string()),
        }
        out.push_str(&format!("</{name}>"));
    }
    let mut fields = String::new();
    for (k, v) in page.as_object().into_iter().flatten() {
        element(k, v, &mut fields);
    }
    if let Some(token) = token {
        fields.push_str(&format!("<nextToken>{token}</nextToken>"));
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/xml;charset=UTF-8")],
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{operation}Response \
             xmlns=\"http://ec2.amazonaws.com/doc/2016-11-15/\"><requestId>00000000-0000-0000-0000-000000000000\
             </requestId>{fields}</{operation}Response>"
        ),
    )
        .into_response()
}

/// STS `AssumeRole`: credentials under the fixture's access key, good for a day.
fn assume_role_response(page: &Value) -> Response {
    let akid = page["AccessKeyId"].as_str().unwrap_or_default();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/xml")],
        format!(
            "<AssumeRoleResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><AssumeRoleResult>\
             <AssumedRoleUser><AssumedRoleId>AROAHARNESS:arthur-ai-discovery</AssumedRoleId>\
             <Arn>arn:aws:sts::000000000000:assumed-role/harness/arthur-ai-discovery</Arn></AssumedRoleUser>\
             <Credentials><AccessKeyId>{}</AccessKeyId><SecretAccessKey>fake-assumed-secret</SecretAccessKey>\
             <SessionToken>fake-session-token</SessionToken><Expiration>{}</Expiration></Credentials>\
             </AssumeRoleResult><ResponseMetadata><RequestId>00000000-0000-0000-0000-000000000000</RequestId>\
             </ResponseMetadata></AssumeRoleResponse>",
            xml(akid),
            (std::time::SystemTime::now() + std::time::Duration::from_secs(86400))
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| iso8601(d.as_secs()))
                .unwrap_or_default()
        ),
    )
        .into_response()
}

/// Seconds since the epoch as `YYYY-MM-DDTHH:MM:SSZ`.
fn iso8601(secs: u64) -> String {
    let (days, rem) = (secs / 86400, secs % 86400);
    // Howard Hinnant's civil_from_days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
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
        Protocol::Json11 | Protocol::LogsJson | Protocol::Json11Lower => (
            status,
            [(header::CONTENT_TYPE, "application/x-amz-json-1.1")],
            json!({"__type": code, "message": message}).to_string(),
        )
            .into_response(),
        Protocol::Ec2Query | Protocol::Ec2 => (
            status,
            [(header::CONTENT_TYPE, "text/xml;charset=UTF-8")],
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Response><Errors><Error><Code>{}</Code>\
                 <Message>{}</Message></Error></Errors><RequestID>00000000-0000-0000-0000-000000000000</RequestID>\
                 </Response>",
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
                .map(|(k, v)| format!("<{k}>{}</{k}>", xml_value(v)))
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

/// A field's XML: an object's members nested, as AssumeRole's `Credentials`.
fn xml_value(v: &Value) -> String {
    match v {
        Value::Object(m) => m.iter().map(|(k, v)| format!("<{k}>{}</{k}>", xml_value(v))).collect(),
        other => xml(other.as_str().unwrap_or_default()),
    }
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
