//! Reading an account's Bedrock agents, AgentCore runtimes and gateways, and CloudTrail
//! model calls. Port of `discovery/cloud/aws_bedrock/client.py`.
//!
//! Read-only: ListAgents, ListAgentRuntimes, ListGateways, ListGatewayTargets,
//! LookupEvents and GetCallerIdentity. LIST, NEVER DESCRIBE, as upstream.
//!
//! A listing returns what it read before a failure alongside the failure, where the
//! Python yields items as it pages and raises part-way: the connector keeps the items
//! either way, so the records are the same.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use aws_config::{Region, SdkConfig, retry::RetryConfig};
use aws_sdk_cloudtrail::types::{LookupAttribute, LookupAttributeKey};
use aws_smithy_types::{DateTime as SmithyTime, error::metadata::ProvideErrorMetadata};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::Value;

use deckard_core::scan::ScanError;

pub const MODEL_CALL_EVENTS: &[&str] =
    &["Converse", "ConverseStream", "InvokeModel", "InvokeModelWithResponseStream"];
const EVENT_SOURCE: &str = "bedrock.amazonaws.com";
const API_CALL: &str = "AwsApiCall";
const LOOKUP_INTERVAL: Duration = Duration::from_millis(500);
const LOOKUP_PAGE_SIZE: i32 = 50;
const LIST_PAGE_SIZE: i32 = 100;
const MAX_PAGES: usize = 1000;
/// `discovery.retry`.
const MAX_ATTEMPTS: u32 = 5;
const BACKOFF_BASE_SECONDS: f64 = 1.0;
const BACKOFF_CAP_SECONDS: f64 = 30.0;

const REFUSED_CODES: &[&str] = &[
    "AuthFailure",
    "ExpiredToken",
    "ExpiredTokenException",
    "IncompleteSignature",
    "InvalidClientTokenId",
    "InvalidSignatureException",
    "SignatureDoesNotMatch",
    "UnrecognizedClientException",
];
const DENIED_CODES: &[&str] =
    &["AccessDenied", "AccessDeniedException", "OptInRequired", "UnauthorizedOperation"];
pub const REFUSED_CALL_CODES: &[&str] = &["AccessDenied", "AccessDeniedException", "UnauthorizedOperation"];
const THROTTLED_CODES: &[&str] = &["ThrottlingException", "Throttling", "TooManyRequestsException"];

/// `BedrockError`.
#[derive(Debug, Clone)]
pub struct BedrockError {
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<String>,
}

impl From<BedrockError> for ScanError {
    fn from(e: BedrockError) -> Self {
        ScanError::Vendor { kind: "BedrockError", message: e.message, status: e.status, code: e.code }
    }
}

pub struct Identity {
    pub account: String,
    pub partition: String,
}

pub struct ModelCall {
    pub caller_arn: String,
    pub caller_type: String,
    pub model_id: Option<String>,
    pub event_time: DateTime<FixedOffset>,
    pub error_code: Option<String>,
}

impl ModelCall {
    pub fn refused(&self) -> bool {
        self.error_code.as_deref().is_some_and(|c| REFUSED_CALL_CODES.contains(&c))
    }
}

/// A list summary, as the connector reads it. `updated` is None when AWS sent none.
pub struct Summary {
    pub id: String,
    pub arn: String,
    pub name: String,
    pub updated: Option<DateTime<FixedOffset>>,
    pub kind: Option<String>,
}

/// What a listing read, and why it stopped early if it did.
pub type Listing<T> = (Vec<T>, Option<BedrockError>);

pub struct BedrockClient {
    config: SdkConfig,
    last_lookup: HashMap<String, Instant>,
}

impl BedrockClient {
    pub fn new(config: SdkConfig) -> Self {
        Self { config, last_lookup: HashMap::new() }
    }

    fn region(region: &str) -> Region {
        Region::new(region.to_string())
    }

    pub async fn identity(&self, region: &str) -> Result<Identity, BedrockError> {
        let conf = aws_sdk_sts::config::Builder::from(&self.config).region(Self::region(region)).build();
        let body = aws_sdk_sts::Client::from_conf(conf)
            .get_caller_identity()
            .send()
            .await
            .map_err(|e| error("sts", "GetCallerIdentity", region, e))?;
        let account = body.account().unwrap_or_default().to_string();
        let arn = body.arn().unwrap_or_default();
        let parts: Vec<&str> = arn.split(':').collect();
        if account.is_empty() || parts.len() < 2 || parts[1].is_empty() {
            return Err(BedrockError {
                message: "STS GetCallerIdentity answered without an account or ARN".into(),
                status: Some(200),
                code: None,
            });
        }
        Ok(Identity { account, partition: parts[1].to_string() })
    }

    pub async fn agents(&self, region: &str) -> Listing<Summary> {
        let conf = aws_sdk_bedrockagent::config::Builder::from(&self.config).region(Self::region(region)).build();
        let client = aws_sdk_bedrockagent::Client::from_conf(conf);
        paged(|token| {
            let client = client.clone();
            async move {
                let page = client
                    .list_agents()
                    .max_results(LIST_PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("bedrock-agent", "ListAgents", region, e))?;
                let items = page
                    .agent_summaries()
                    .iter()
                    .map(|a| Summary {
                        id: a.agent_id().to_string(),
                        arn: String::new(),
                        name: a.agent_name().to_string(),
                        updated: reported(a.updated_at()),
                        kind: None,
                    })
                    .collect();
                Ok((items, page.next_token().map(str::to_string)))
            }
        })
        .await
    }

    pub async fn agent_runtimes(&self, region: &str) -> Listing<Summary> {
        let client = self.agentcore(region);
        paged(|token| {
            let client = client.clone();
            async move {
                let page = client
                    .list_agent_runtimes()
                    .max_results(LIST_PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("bedrock-agentcore-control", "ListAgentRuntimes", region, e))?;
                let items = page
                    .agent_runtimes()
                    .iter()
                    .map(|r| Summary {
                        id: r.agent_runtime_id().to_string(),
                        arn: r.agent_runtime_arn().to_string(),
                        name: r.agent_runtime_name().to_string(),
                        updated: reported(r.last_updated_at()),
                        kind: None,
                    })
                    .collect();
                Ok((items, page.next_token().map(str::to_string)))
            }
        })
        .await
    }

    pub async fn gateways(&self, region: &str) -> Listing<Summary> {
        let client = self.agentcore(region);
        paged(|token| {
            let client = client.clone();
            async move {
                let page = client
                    .list_gateways()
                    .max_results(LIST_PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("bedrock-agentcore-control", "ListGateways", region, e))?;
                let items = page
                    .items()
                    .iter()
                    .map(|g| Summary {
                        id: g.gateway_id().to_string(),
                        arn: String::new(),
                        name: g.name().to_string(),
                        updated: reported(g.updated_at()),
                        kind: None,
                    })
                    .collect();
                Ok((items, page.next_token().map(str::to_string)))
            }
        })
        .await
    }

    pub async fn gateway_targets(&self, region: &str, gateway_id: &str) -> Listing<Summary> {
        let client = self.agentcore(region);
        paged(|token| {
            let client = client.clone();
            let gateway_id = gateway_id.to_string();
            async move {
                let page = client
                    .list_gateway_targets()
                    .gateway_identifier(gateway_id)
                    .max_results(LIST_PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("bedrock-agentcore-control", "ListGatewayTargets", region, e))?;
                let items = page
                    .items()
                    .iter()
                    .map(|t| Summary {
                        id: t.target_id().to_string(),
                        arn: String::new(),
                        name: t.name().to_string(),
                        updated: reported(t.updated_at()),
                        kind: t.target_type().map(|k| k.as_str().to_string()),
                    })
                    .collect();
                Ok((items, page.next_token().map(str::to_string)))
            }
        })
        .await
    }

    fn agentcore(&self, region: &str) -> aws_sdk_bedrockagentcorecontrol::Client {
        let conf = aws_sdk_bedrockagentcorecontrol::config::Builder::from(&self.config)
            .region(Self::region(region))
            .build();
        aws_sdk_bedrockagentcorecontrol::Client::from_conf(conf)
    }

    /// `model_calls`: the region's Bedrock model calls in [start, end), paced to
    /// LookupEvents' two requests a second and retried here while throttled.
    pub async fn model_calls(
        &mut self,
        region: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Listing<ModelCall> {
        let conf = aws_sdk_cloudtrail::config::Builder::from(&self.config)
            .region(Self::region(region))
            .retry_config(RetryConfig::standard().with_max_attempts(1))
            .build();
        let client = aws_sdk_cloudtrail::Client::from_conf(conf);
        let attribute = LookupAttribute::builder()
            .attribute_key(LookupAttributeKey::EventSource)
            .attribute_value(EVENT_SOURCE)
            .build()
            .expect("both fields set");
        let mut calls = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut attempt = 1;
            let page = loop {
                if let Some(last) = self.last_lookup.get(region) {
                    let wait = LOOKUP_INTERVAL.saturating_sub(last.elapsed());
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                }
                self.last_lookup.insert(region.to_string(), Instant::now());
                let result = client
                    .lookup_events()
                    .lookup_attributes(attribute.clone())
                    .start_time(SmithyTime::from_millis(start.timestamp_millis()))
                    .end_time(SmithyTime::from_millis(end.timestamp_millis()))
                    .max_results(LOOKUP_PAGE_SIZE)
                    .set_next_token(token.clone())
                    .send()
                    .await;
                match result {
                    Ok(page) => break page,
                    Err(e) => {
                        let throttled = e.code().is_some_and(|c| THROTTLED_CODES.contains(&c));
                        if throttled && attempt < MAX_ATTEMPTS {
                            tokio::time::sleep(backoff(attempt)).await;
                            attempt += 1;
                            continue;
                        }
                        return (calls, Some(error("cloudtrail", "LookupEvents", region, e)));
                    }
                }
            };
            for raw in page.events() {
                if let Some(call) = model_call(raw) {
                    calls.push(call);
                }
            }
            let next = page.next_token().map(str::to_string);
            if next.as_deref().is_none_or(str::is_empty) || next == token {
                return (calls, None);
            }
            token = next;
        }
        eprintln!(
            "CloudTrail in {region}: stopped after {MAX_PAGES} pages of LookupEvents; the caller list \
             for this region is incomplete"
        );
        (calls, None)
    }
}

/// `_listing`: pages until AWS gives no new token, MAX_PAGES at most.
async fn paged<F, Fut>(mut fetch: F) -> Listing<Summary>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<Summary>, Option<String>), BedrockError>>,
{
    let mut items = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        match fetch(token.clone()).await {
            Err(e) => return (items, Some(e)),
            Ok((page, next)) => {
                items.extend(page);
                if next.as_deref().is_none_or(str::is_empty) || next == token {
                    return (items, None);
                }
                token = next;
            }
        }
    }
    eprintln!("a listing stopped after {MAX_PAGES} pages; the list is incomplete");
    (items, None)
}

fn backoff(attempt: u32) -> Duration {
    let window = (BACKOFF_BASE_SECONDS * 2f64.powi(attempt as i32 - 1)).min(BACKOFF_CAP_SECONDS);
    Duration::from_secs_f64(rand::random::<f64>() * window)
}

/// The SDK's timestamp as a UTC datetime, truncated to microseconds as Python's is.
fn time(t: &SmithyTime) -> DateTime<FixedOffset> {
    let micros = t.subsec_nanos() / 1000;
    Utc.timestamp_opt(t.secs(), micros * 1000).single().expect("in range").fixed_offset()
}

/// `_error`: the client's own error for an SDK failure, with the status
/// `failure_code` reads.
fn error<E, R>(service: &str, operation: &str, region: &str, e: aws_smithy_runtime_api::client::result::SdkError<E, R>) -> BedrockError
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    use aws_smithy_runtime_api::client::result::SdkError;
    match &e {
        SdkError::ServiceError(context) => {
            let err = context.err();
            let code = err.code().unwrap_or_default().to_string();
            let message: String = err.message().unwrap_or_default().trim().chars().take(300).collect();
            let status = if REFUSED_CODES.contains(&code.as_str()) {
                Some(401)
            } else if DENIED_CODES.contains(&code.as_str()) {
                Some(403)
            } else {
                None
            };
            BedrockError {
                message: format!(
                    "{service} {operation} in {region} failed: {code}{}",
                    if message.is_empty() { String::new() } else { format!(": {message}") }
                ),
                status,
                code: (!code.is_empty()).then_some(code),
            }
        }
        _ => BedrockError {
            message: format!(
                "{service} in {region} could not be reached: {}. The service may not be offered in \
                 this region, or the region may not be enabled for the account.",
                aws_smithy_types::error::display::DisplayErrorContext(&e)
            ),
            status: None,
            code: None,
        },
    }
}

/// `_model_call`: the call one LookupEvents event records, or None if it is not one.
fn model_call(raw: &aws_sdk_cloudtrail::types::Event) -> Option<ModelCall> {
    if !MODEL_CALL_EVENTS.contains(&raw.event_name().unwrap_or_default()) {
        return None;
    }
    let detail: Value = serde_json::from_str(raw.cloud_trail_event().unwrap_or_default()).ok()?;
    let detail = detail.as_object()?;
    if detail.get("eventType").and_then(Value::as_str) != Some(API_CALL) {
        return None;
    }
    if !MODEL_CALL_EVENTS.contains(&detail.get("eventName").and_then(Value::as_str).unwrap_or_default()) {
        return None;
    }
    let empty = serde_json::Map::new();
    let object = |v: Option<&Value>| -> serde_json::Map<String, Value> {
        v.and_then(Value::as_object).cloned().unwrap_or_else(|| empty.clone())
    };
    let who = object(detail.get("userIdentity"));
    let context = object(who.get("sessionContext"));
    let issuer = object(context.get("sessionIssuer"));
    let caller = truthy_str(issuer.get("arn")).or_else(|| truthy_str(who.get("arn")))?;
    let when = event_time(detail.get("eventTime"))
        .or_else(|| raw.event_time().map(time))?;
    let params = object(detail.get("requestParameters"));
    Some(ModelCall {
        caller_arn: caller,
        caller_type: truthy_str(who.get("type")).unwrap_or_default(),
        model_id: truthy_str(params.get("modelId")),
        event_time: when,
        error_code: truthy_str(detail.get("errorCode")),
    })
}

/// Python's `str(value)` for a truthy value, else None.
fn truthy_str(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) if n.as_f64() != Some(0.0) => Some(n.to_string()),
        Value::Bool(true) => Some("True".into()),
        _ => None,
    }
}

/// `_event_time`: `datetime.fromisoformat`, a naive time read as UTC.
fn event_time(v: Option<&Value>) -> Option<DateTime<FixedOffset>> {
    let text = v?.as_str()?.replace('Z', "+00:00");
    if let Ok(t) = DateTime::parse_from_rfc3339(&text) {
        return Some(t);
    }
    if let Ok(t) = DateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S%.f%:z") {
        return Some(t);
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&text, format) {
            return Some(t.and_utc().fixed_offset());
        }
    }
    NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .ok()
        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().fixed_offset())
}

/// An update time AWS reported, or None when it sent none.
///
/// The SDK cannot say "none": a member the model marks required but the response
/// leaves out is filled in with a default by the SDK's error correction, which for a
/// timestamp is the epoch. botocore leaves the key out and upstream skips the record,
/// so the epoch is read back as "not reported" here. Found by the differential test.
fn reported(t: &SmithyTime) -> Option<DateTime<FixedOffset>> {
    (t.secs() != 0 || t.subsec_nanos() != 0).then(|| time(t))
}
