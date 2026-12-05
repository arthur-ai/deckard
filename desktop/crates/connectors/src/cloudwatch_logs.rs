//! CloudWatch Logs' side of a network scan (vendor `aws_network`). Port of
//! `discovery/network/cloudwatch_logs/{client,connector}.py`; their docstrings are the
//! spec.
//!
//! Reads each log group's events over the lookback with `FilterLogEvents`, page by
//! page, pulls who called what out of each line with the source's `log_format` (a preset
//! or a custom regex), keeps the calls to inference hosts, and folds them into one record
//! per calling host (instance, interface, or address in a VPC).
//!
//! WHAT AWS ANSWERED. A refused call is botocore's `ClientError`, in its words (`An error
//! occurred (Code) when calling the Operation operation: message`), with the status
//! `failure_code` reads: 401 for a refused credential, 403 for a denied one. Throttling is
//! retried here, five attempts, as the engine does with botocore's own retries off.
//!
//! DIFFERENCES. A failure to reach AWS at all is reported in the Rust SDK's words.

use std::collections::BTreeMap;

use aws_config::{BehaviorVersion, Region, retry::RetryConfig, timeout::TimeoutConfig};
use aws_credential_types::Credentials;
use aws_smithy_types::error::metadata::ProvideErrorMetadata;
use chrono::{TimeZone, Utc};
use regex::Regex;
use serde_json::Value;

use deckard_core::{
    Sink,
    config::Scan,
    py::repr,
    scan::{self as run, Publisher, Record, ScanError},
};

use crate::network::{
    self,
    extractor::{self, Extractor},
    hosts::DestinationMatcher,
    records::TrafficSources,
};

pub const VENDOR: &str = "aws_network";
const REGION_FIELD: &str = "region";
const LOG_GROUP_NAMES_FIELD: &str = "log_group_names";
const LOG_FORMAT_FIELD: &str = "log_format";
const EXTRACTION_REGEX_FIELD: &str = "extraction_regex";
const ACCESS_KEY_ID_FIELD: &str = "access_key_id";
const SECRET_ACCESS_KEY_FIELD: &str = "secret_access_key";
const ROLE_ARN_FIELD: &str = "role_arn";
const EXTERNAL_ID_FIELD: &str = "external_id";
const CUSTOM_LOG_FORMAT: &str = "custom";
pub const ALLOW_DEFAULT_CREDENTIALS_ENV_VAR: &str = "ARTHUR_ENGINE_AWS_NETWORK_ALLOW_DEFAULT_CREDENTIALS";
pub const SENSITIVE_FIELDS: &[&str] = &[SECRET_ACCESS_KEY_FIELD];
const MAX_LOG_GROUPS: usize = 20;
const MAX_EVENTS: usize = 1_000_000;
const BATCH_SIZE: usize = 500;
const PAGE_LIMIT: i32 = 10_000;
const ROLE_SESSION_SECONDS: i32 = 3600;
const MAX_ATTEMPTS: u32 = 5;

const REFUSED_CREDENTIAL: &[&str] = &[
    "UnrecognizedClientException",
    "InvalidClientTokenId",
    "InvalidSignatureException",
    "SignatureDoesNotMatch",
    "IncompleteSignature",
    "ExpiredToken",
    "ExpiredTokenException",
    "InvalidAccessKeyId",
    "AuthFailure",
];
const DENIED: &[&str] = &["AccessDenied", "AccessDeniedException", "UnauthorizedOperation"];
const PASSING: &[&str] = &[
    "ThrottlingException",
    "Throttling",
    "TooManyRequestsException",
    "LimitExceededException",
    "ServiceUnavailableException",
    "RequestLimitExceeded",
];

struct Settings {
    region: String,
    log_groups: Vec<String>,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    role_arn: Option<String>,
    external_id: Option<String>,
}

fn field(map: &BTreeMap<String, String>, key: &str) -> Option<String> {
    map.get(key).map(|v| deckard_core::py::strip(v).to_string()).filter(|v| !v.is_empty())
}

/// `settings_from`.
fn settings_from(
    credentials: &BTreeMap<String, String>,
    source_fields: &BTreeMap<String, String>,
) -> Result<Settings, ScanError> {
    let config = |m: String| ScanError::Configuration(m);
    let region = field(source_fields, REGION_FIELD).unwrap_or_default().to_lowercase();
    let log_groups = network::list(source_fields.get(LOG_GROUP_NAMES_FIELD));
    let missing: Vec<&str> = [(REGION_FIELD, region.is_empty()), (LOG_GROUP_NAMES_FIELD, log_groups.is_empty())]
        .iter()
        .filter(|(_, empty)| *empty)
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(config(format!("CloudWatch Logs source is missing required field(s): {}.", missing.join(", "))));
    }
    if !Regex::new(r"^[a-z]{2}(?:-[a-z]+)+-\d{1,2}$").unwrap().is_match(&region) {
        return Err(config(format!("CloudWatch Logs {REGION_FIELD} is not an AWS region code. Expected e.g. us-east-1.")));
    }
    if log_groups.len() > MAX_LOG_GROUPS {
        return Err(config(format!(
            "CloudWatch Logs {LOG_GROUP_NAMES_FIELD} names {} log groups; a source reads at most {MAX_LOG_GROUPS}. Split them across sources.",
            log_groups.len()
        )));
    }
    // `{1,512}` as a length check: Rust's regex compiles a Unicode `\w` 512 times over.
    let name = Regex::new(r"^[\w#./-]+$").unwrap();
    let arn = Regex::new(r"^arn:aws[a-z-]*:logs:[a-z0-9-]+:\d{12}:log-group:([\w#./-]+)$").unwrap();
    let valid = |g: &str| {
        (name.is_match(g) && g.chars().count() <= 512) || arn.captures(g).is_some_and(|c| c[1].chars().count() <= 512)
    };
    if let Some(bad) = log_groups.iter().position(|g| !valid(g)) {
        return Err(config(format!(
            "CloudWatch Logs {LOG_GROUP_NAMES_FIELD} entry {} is neither a log group name nor a log group ARN (without the trailing :*).",
            bad + 1
        )));
    }
    let access_key_id = field(source_fields, ACCESS_KEY_ID_FIELD);
    let secret = field(credentials, SECRET_ACCESS_KEY_FIELD);
    if access_key_id.is_some() != secret.is_some() {
        return Err(config(format!(
            "CloudWatch Logs source has only one of {ACCESS_KEY_ID_FIELD} and {SECRET_ACCESS_KEY_FIELD}. Set both, or neither to use the engine's own credentials."
        )));
    }
    if access_key_id.is_none() && !deckard_core::ambient::allowed(ALLOW_DEFAULT_CREDENTIALS_ENV_VAR) {
        return Err(config(format!(
            "CloudWatch Logs source has no {ACCESS_KEY_ID_FIELD} and {SECRET_ACCESS_KEY_FIELD}. Set them on the source, or set {ALLOW_DEFAULT_CREDENTIALS_ENV_VAR}=true on this engine to use its own AWS credentials."
        )));
    }
    let role_arn = field(source_fields, ROLE_ARN_FIELD);
    let external_id = field(source_fields, EXTERNAL_ID_FIELD);
    if let Some(r) = &role_arn
        && !Regex::new(r"^arn:aws[a-z-]*:iam::\d{12}:role/[\w+=,.@/-]+$").unwrap().is_match(r)
    {
        return Err(config(format!(
            "CloudWatch Logs {ROLE_ARN_FIELD} is not an IAM role ARN. Expected arn:aws:iam::<account>:role/<name>."
        )));
    }
    if external_id.is_some() && role_arn.is_none() {
        return Err(config(format!(
            "CloudWatch Logs {EXTERNAL_ID_FIELD} is set without {ROLE_ARN_FIELD}; an external ID is only sent when assuming a role."
        )));
    }
    let mut groups: Vec<String> = Vec::new();
    for g in log_groups {
        if !groups.contains(&g) {
            groups.push(g);
        }
    }
    Ok(Settings { region, log_groups: groups, access_key_id, secret_access_key: secret, role_arn, external_id })
}

/// `extraction_pattern_from`.
fn extraction_pattern_from(source_fields: &BTreeMap<String, String>) -> Result<String, ScanError> {
    let config = |m: String| ScanError::Configuration(m);
    let log_format = field(source_fields, LOG_FORMAT_FIELD).unwrap_or_default();
    if log_format.is_empty() {
        return Err(config(format!("CloudWatch Logs source is missing required field(s): {LOG_FORMAT_FIELD}.")));
    }
    if log_format != CUSTOM_LOG_FORMAT {
        return match extractor::PRESETS.iter().find(|(n, _)| *n == log_format) {
            Some((_, p)) => Ok(p.to_string()),
            None => {
                let names: Vec<&str> =
                    extractor::PRESETS.iter().map(|(n, _)| *n).chain([CUSTOM_LOG_FORMAT]).collect();
                Err(config(format!("CloudWatch Logs {LOG_FORMAT_FIELD} must be one of {}.", names.join(", "))))
            }
        };
    }
    let pattern = source_fields.get(EXTRACTION_REGEX_FIELD).cloned().unwrap_or_default();
    if deckard_core::py::strip(&pattern).is_empty() {
        return Err(config(format!(
            "CloudWatch Logs {LOG_FORMAT_FIELD} {CUSTOM_LOG_FORMAT} needs {EXTRACTION_REGEX_FIELD}: a regex with named groups src and dest."
        )));
    }
    if let Some(problem) = extractor::pattern_problem(&pattern) {
        return Err(config(format!("CloudWatch Logs {EXTRACTION_REGEX_FIELD} {problem}.")));
    }
    Ok(pattern)
}

/// Run one (source, config) of vendor `aws_network` to its outcome. Blocking.
pub fn run_scan(
    scan: &Scan,
    sink: &mut dyn Sink,
    emit_scan_outcomes: bool,
    should_stop: Option<deckard_core::registry::StopCheck<'_>>,
) -> Value {
    let mut publisher = run::start(scan, sink);
    if let Some(stop) = should_stop {
        publisher.stop_when(stop);
    }
    let result = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(self::scan(scan, &mut publisher)),
        Err(e) => Err(ScanError::other("RuntimeError", e.to_string())),
    };
    run::finish(publisher, result, emit_scan_outcomes)
}

/// botocore's `ClientError`, with the status `with_vendor_status` sets on it.
fn client_error<E, R>(operation: &str, e: aws_smithy_runtime_api::client::result::SdkError<E, R>) -> (ScanError, String)
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug + HttpStatus,
{
    use aws_smithy_runtime_api::client::result::SdkError;
    match &e {
        SdkError::ServiceError(context) => {
            let code = context.err().code().unwrap_or_default().to_string();
            let message = context.err().message().filter(|m| !m.is_empty()).unwrap_or("Unknown").to_string();
            let status = if REFUSED_CREDENTIAL.contains(&code.as_str()) {
                Some(401)
            } else if DENIED.contains(&code.as_str()) {
                Some(403)
            } else {
                Some(context.raw().status_code())
            };
            (
                ScanError::Vendor {
                    kind: modeled_error(operation, &code),
                    message: format!("An error occurred ({code}) when calling the {operation} operation: {message}"),
                    status,
                    code: Some(code.clone()),
                },
                code,
            )
        }
        SdkError::TimeoutError(_) => (
            ScanError::other(
                "TimeoutError",
                format!("{operation}: AWS did not answer in time: {}", aws_smithy_types::error::display::DisplayErrorContext(&e)),
            ),
            String::new(),
        ),
        _ => (
            ScanError::other(
                "ConnectionError",
                format!(
                    "{operation}: AWS unreachable: {}. The engine needs a network path to the CloudWatch Logs endpoint for the source's region.",
                    aws_smithy_types::error::display::DisplayErrorContext(&e)
                ),
            ),
            String::new(),
        ),
    }
}

/// The exception type botocore raises for an error code: the service's modeled
/// exception, named after the code, or plain `ClientError`.
fn modeled_error(operation: &str, code: &str) -> &'static str {
    const LOGS: &[&str] = &[
        "AccessDeniedException",
        "ConflictException",
        "DataAlreadyAcceptedException",
        "InternalServerException",
        "InvalidOperationException",
        "InvalidParameterException",
        "InvalidSequenceTokenException",
        "LimitExceededException",
        "MalformedQueryException",
        "OperationAbortedException",
        "ResourceAlreadyExistsException",
        "ResourceNotFoundException",
        "ServiceQuotaExceededException",
        "ServiceUnavailableException",
        "ThrottlingException",
        "TooManyTagsException",
        "UnrecognizedClientException",
        "ValidationException",
    ];
    const STS: &[&str] = &[
        "ExpiredTokenException",
        "IDPCommunicationError",
        "IDPRejectedClaim",
        "InvalidAuthorizationMessageException",
        "InvalidIdentityToken",
        "MalformedPolicyDocument",
        "PackedPolicyTooLarge",
        "RegionDisabledException",
    ];
    let modeled = if operation == "AssumeRole" { STS } else { LOGS };
    modeled.iter().find(|c| **c == code).copied().unwrap_or("ClientError")
}

/// The HTTP status of a raw response, whatever the SDK calls its type.
pub trait HttpStatus {
    fn status_code(&self) -> u16;
}

impl HttpStatus for aws_smithy_runtime_api::http::Response {
    fn status_code(&self) -> u16 {
        self.status().as_u16()
    }
}

/// `backoff_seconds(attempt, None)`.
fn backoff(attempt: u32) -> std::time::Duration {
    let window = (2f64.powi(attempt as i32 - 1)).min(30.0);
    std::time::Duration::from_secs_f64(rand::random::<f64>() * window)
}

async fn logs_client(settings: &Settings) -> Result<aws_sdk_cloudwatchlogs::Client, ScanError> {
    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new(settings.region.clone()))
        .retry_config(RetryConfig::disabled())
        .timeout_config(
            TimeoutConfig::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(30))
                .build(),
        );
    if let (Some(id), Some(secret)) = (&settings.access_key_id, &settings.secret_access_key) {
        loader = loader.credentials_provider(Credentials::new(id, secret, None, None, "source"));
    }
    let mut config = loader.load().await;
    if let Some(role_arn) = &settings.role_arn {
        let sts = aws_sdk_sts::Client::new(&config);
        let mut request = sts
            .assume_role()
            .role_arn(role_arn)
            .role_session_name("arthur-discovery-cloudwatch-logs")
            .duration_seconds(ROLE_SESSION_SECONDS);
        if let Some(external_id) = &settings.external_id {
            request = request.external_id(external_id);
        }
        let assumed = request.send().await.map_err(|e| client_error("AssumeRole", e).0)?;
        let creds = assumed.credentials().ok_or_else(|| ScanError::other("KeyError", "'Credentials'"))?;
        config = config
            .into_builder()
            .credentials_provider(aws_credential_types::provider::SharedCredentialsProvider::new(Credentials::new(
                creds.access_key_id(),
                creds.secret_access_key(),
                Some(creds.session_token().to_string()),
                None,
                "assumed-role",
            )))
            .build();
    }
    Ok(aws_sdk_cloudwatchlogs::Client::new(&config))
}

struct Page {
    events: Vec<(String, i64)>,
    next_token: Option<String>,
}

/// `_page`: one FilterLogEvents page, throttling retried.
async fn page(
    client: &aws_sdk_cloudwatchlogs::Client,
    settings: &Settings,
    group: &str,
    start_ms: i64,
    end_ms: i64,
    token: Option<&str>,
) -> Result<Page, ScanError> {
    for attempt in 1..=MAX_ATTEMPTS {
        let result = client
            .filter_log_events()
            .log_group_identifier(group)
            .start_time(start_ms)
            .end_time(end_ms)
            .limit(PAGE_LIMIT)
            .set_next_token(token.map(str::to_string))
            .send()
            .await;
        match result {
            Ok(out) => {
                let Some(raw) = out.events else {
                    return Err(ScanError::Vendor {
                        kind: "CloudWatchLogsError",
                        message: "CloudWatch Logs answered FilterLogEvents without an events list".into(),
                        status: Some(200),
                        code: None,
                    });
                };
                let events = raw
                    .into_iter()
                    .filter_map(|e| Some((e.message?.trim_end_matches('\n').to_string(), e.timestamp?)))
                    .collect();
                return Ok(Page { events, next_token: out.next_token });
            }
            Err(e) => {
                let retryable_transport = matches!(
                    e,
                    aws_smithy_runtime_api::client::result::SdkError::DispatchFailure(_)
                        | aws_smithy_runtime_api::client::result::SdkError::TimeoutError(_)
                );
                let (error, code) = client_error("FilterLogEvents", e);
                if (PASSING.contains(&code.as_str()) || retryable_transport) && attempt < MAX_ATTEMPTS {
                    tokio::time::sleep(backoff(attempt)).await;
                    continue;
                }
                return Err(match code.as_str() {
                    "ResourceNotFoundException" => ScanError::Configuration(format!(
                        "CloudWatch Logs has no log group {} in {}. Check log_group_names and region; a log group shared from another account must be given by ARN.",
                        repr(group),
                        settings.region
                    )),
                    "InvalidParameterException" => {
                        let message = match &error {
                            ScanError::Vendor { message, .. } => {
                                message.split_once("operation: ").map(|(_, m)| m).unwrap_or_default().to_string()
                            }
                            _ => String::new(),
                        };
                        let message = if message == "Unknown" { String::new() } else { message };
                        ScanError::Configuration(format!(
                            "CloudWatch Logs refused log group {} ({message}). Check log_group_names.",
                            repr(group)
                        ))
                    }
                    _ => error,
                });
            }
        }
    }
    unreachable!("the last attempt returns")
}

async fn scan(scan: &Scan, publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    let settings = settings_from(&scan.credentials, &scan.source_fields)?;
    let mut extractor = Extractor::new(&extraction_pattern_from(&scan.source_fields)?)
        .map_err(|e| ScanError::other("ValueError", e))?;
    let matcher = DestinationMatcher::new(&network::extra_destinations_from(&scan.source_fields)?);
    if !deckard_core::py::strip(&scan.query).is_empty() {
        log::warn!(
            "CloudWatch Logs sources have no query; the source config's query is ignored. The source's log_format reads the lines."
        );
    }
    let end_ms = Utc::now().timestamp_millis();
    let start_ms = if scan.lookback_hours > 0 { end_ms - scan.lookback_hours as i64 * 3_600_000 } else { 0 };
    log::info!(
        "CloudWatch Logs scan starting against {} log group(s) in {}, lookback {}, {} known inference host(s), {} extra range(s)",
        settings.log_groups.len(),
        settings.region,
        if scan.lookback_hours > 0 { format!("{}h", scan.lookback_hours) } else { "all retained logs".into() },
        matcher.hosts.len(),
        matcher.networks.len()
    );
    if publisher.should_stop() {
        return Ok(());
    }
    let client = logs_client(&settings).await?;
    let mut sources = TrafficSources::new(&settings.region);
    let (mut read, mut matched, mut capped) = (0usize, 0usize, false);
    'groups: for group in &settings.log_groups {
        let mut token: Option<String> = None;
        loop {
            if publisher.should_stop() {
                break;
            }
            let page = page(&client, &settings, group, start_ms, end_ms, token.as_deref()).await?;
            for (message, timestamp_ms) in page.events.iter().take(MAX_EVENTS - read) {
                read += 1;
                let Some(line) = extractor.extract(message) else { continue };
                let Some(destination) = matcher.matches(&line.dest) else { continue };
                matched += 1;
                let seen_at = Utc.timestamp_millis_opt(*timestamp_ms).single().map(|t| t.fixed_offset());
                if let Some(seen_at) = seen_at {
                    sources.add(&line, destination, seen_at);
                }
            }
            if read >= MAX_EVENTS {
                capped = true;
                break 'groups;
            }
            match page.next_token.filter(|t| !t.is_empty()) {
                Some(next) if token.as_deref() != Some(next.as_str()) => token = Some(next),
                _ => break,
            }
        }
        if publisher.should_stop() {
            break;
        }
    }
    let records = sources.records(VENDOR);
    let counts = &extractor.counts;
    log::info!(
        "CloudWatch Logs scan read {read} event(s): {} extracted, {} did not match the extractor, {matched} calls to inference hosts from {} source(s)",
        counts.extracted,
        counts.unmatched,
        sources.len()
    );
    for (provider, count) in sources.calls_by_provider() {
        log::info!("CloudWatch Logs: {count} source(s) called {provider}");
    }
    if capped {
        log::warn!("CloudWatch Logs scan stopped at its {MAX_EVENTS}-event cap, so later events were not read.");
    }
    let mut records = records.into_iter();
    loop {
        let batch: Vec<Record> = records.by_ref().take(BATCH_SIZE).collect();
        if batch.is_empty() {
            break;
        }
        publisher.publish(batch)?;
    }
    Ok(())
}
