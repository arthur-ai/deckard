//! AWS Bedrock's side of a scan. Port of `discovery/cloud/aws_bedrock/connector.py`;
//! its module docstring is the spec, and this follows it part by part.

pub mod client;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, FixedOffset, Utc};
use regex::Regex;
use serde_json::{Value, json};

use client::{BedrockClient, BedrockError, Identity, Listing, ModelCall};

use crate::aws_credentials;
use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::pydantic_datetime,
};

pub const VENDOR: &str = "aws_bedrock";
const REGIONS_FIELD: &str = "regions";
const LIST_AGENTS_FIELD: &str = "list_agents";
const READ_CLOUDTRAIL_FIELD: &str = "read_cloudtrail";
const ALLOW_DEFAULT_CREDENTIALS_ENV_VAR: &str = "ARTHUR_ENGINE_AWS_BEDROCK_ALLOW_DEFAULT_CREDENTIALS";

const BEDROCK_AGENT: &str = "bedrock_agent";
const AGENT_RUNTIME: &str = "agent_runtime";
const IAM_ROLE: &str = "iam_role";
const IAM_USER: &str = "iam_user";
const MCP_SERVER_TARGET: &str = "MCP_SERVER";
const DEFAULT_CLOUDTRAIL_LOOKBACK_DAYS: i64 = 7;
const BATCH_SIZE: usize = 100;
const SSO_ROLE_PATH: &str = "/aws-reserved/sso.amazonaws.com/";
const REFUSED_STATUSES: &[u16] = &[401];
const REGION_NOT_ENABLED_CODES: &[&str] = &["InvalidClientTokenId", "UnrecognizedClientException"];

struct Settings {
    regions: Vec<String>,
    list_agents: bool,
    read_cloudtrail: bool,
}

/// `parse_group_names`: comma-separated, trimmed, de-duplicated in order.
fn parse_names(value: Option<&String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    value
        .map(String::as_str)
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && seen.insert(n.to_string()))
        .map(str::to_string)
        .collect()
}

fn settings_from(fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let regions = parse_names(fields.get(REGIONS_FIELD));
    if regions.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Bedrock source is missing required field '{REGIONS_FIELD}'. It is a source field, not a secret."
        )));
    }
    let pattern = Regex::new(aws_credentials::REGION_NAME).unwrap();
    let bad: Vec<String> = regions.iter().filter(|r| !pattern.is_match(r)).map(|r| format!("'{r}'")).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Bedrock source's '{REGIONS_FIELD}' has value(s) that are not AWS region names: {}. A \
             region name looks like us-east-1.",
            bad.join(", ")
        )));
    }
    let list_agents = toggle(fields, LIST_AGENTS_FIELD)?;
    let read_cloudtrail = toggle(fields, READ_CLOUDTRAIL_FIELD)?;
    if !list_agents && !read_cloudtrail {
        return Err(ScanError::Configuration(format!(
            "Bedrock source has both '{LIST_AGENTS_FIELD}' and '{READ_CLOUDTRAIL_FIELD}' off, so it \
             would read nothing. Turn one on."
        )));
    }
    Ok(Settings { regions, list_agents, read_cloudtrail })
}

fn toggle(fields: &BTreeMap<String, String>, name: &str) -> Result<bool, ScanError> {
    let value = fields.get(name).map(|v| v.trim().to_lowercase()).unwrap_or_default();
    match value.as_str() {
        "" | "true" | "yes" | "1" => Ok(true),
        "false" | "no" | "0" => Ok(false),
        _ => Err(ScanError::Configuration(format!(
            "Bedrock source's '{name}' is '{value}'; it is 'true' or 'false'."
        ))),
    }
}

/// The scan's tallies and the batch being filled: `_Scan`, plus the `batch` list that
/// `BedrockConnector.scan` keeps.
struct State<'p, 'a> {
    publisher: &'p mut Publisher<'a>,
    batch: Vec<Record>,
    identity: Identity,
    identity_region: String,
    counts: BTreeMap<&'static str, usize>,
    people: usize,
    skipped: usize,
    read: usize,
    refused: Vec<BedrockError>,
}

impl State<'_, '_> {
    fn push(&mut self, record: Record) -> Result<(), ScanError> {
        self.batch.push(record);
        if self.batch.len() >= BATCH_SIZE {
            let batch = std::mem::take(&mut self.batch);
            self.publisher.publish(batch)?;
        }
        Ok(())
    }

    fn count(&mut self, key: &'static str) {
        *self.counts.entry(key).or_default() += 1;
    }

    /// `_part`: what a listing read, its refusal logged and kept rather than raised,
    /// unless it is the credential's.
    fn part<T>(&mut self, operation: &str, region: &str, listing: Listing<T>) -> Result<Vec<T>, ScanError> {
        let (items, failure) = listing;
        match failure {
            None => self.read += 1,
            Some(e) => {
                let credential = e.status.is_some_and(|s| REFUSED_STATUSES.contains(&s))
                    && (region == self.identity_region
                        || !e.code.as_deref().is_some_and(|c| REGION_NOT_ENABLED_CODES.contains(&c)));
                if credential {
                    return Err(e.into());
                }
                eprintln!(
                    "WARNING Bedrock {operation} in {region} not read, the rest of the scan goes on: {}",
                    e.message
                );
                self.refused.push(e);
            }
        }
        Ok(items)
    }
}

/// Run one (source, config) of vendor `aws_bedrock` to its outcome, on a runtime of its
/// own: the AWS SDK is async, the `Sink` is not. Call it outside any tokio runtime.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool) -> Value {
    run_scan_until(scan, sink, emit_scan_outcomes, None)
}

/// `run_scan`, honouring a stop check between parts and between regions.
pub fn run_scan_until(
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

pub async fn scan(scan: &Scan, publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    let settings = settings_from(&scan.source_fields)?;
    let config = aws_credentials::sdk_config(
        &scan.credentials,
        &scan.source_fields,
        "Bedrock source",
        ALLOW_DEFAULT_CREDENTIALS_ENV_VAR,
        settings.regions.first().map(String::as_str),
    )
    .await?;
    let mut client = BedrockClient::new(config);
    let end = Utc::now();
    let window = if scan.lookback_hours > 0 {
        Duration::hours(scan.lookback_hours)
    } else {
        Duration::days(DEFAULT_CLOUDTRAIL_LOOKBACK_DAYS)
    };
    let start = end - window;

    let identity = client.identity(&settings.regions[0]).await?;
    eprintln!(
        "Bedrock scan starting in account {}, region(s) {}, using {}.",
        identity.account,
        settings.regions.join(", "),
        aws_credentials::describe(&scan.credentials)
    );
    let mut state = State {
        publisher,
        batch: Vec::new(),
        identity,
        identity_region: settings.regions[0].clone(),
        counts: BTreeMap::new(),
        people: 0,
        skipped: 0,
        read: 0,
        refused: Vec::new(),
    };
    // A stop asked for is honoured between parts: what was read so far is published,
    // and the scan is reported as cancelled.
    'regions: for region in &settings.regions {
        if settings.list_agents {
            if state.publisher.should_stop() {
                break 'regions;
            }
            agents(&mut state, &client, region).await?;
            if state.publisher.should_stop() {
                break 'regions;
            }
            runtimes(&mut state, &client, region).await?;
            if state.publisher.should_stop() {
                break 'regions;
            }
            gateways(&mut state, &client, region).await?;
        }
        if settings.read_cloudtrail {
            if state.publisher.should_stop() {
                break 'regions;
            }
            callers(&mut state, &mut client, region, start, end).await?;
        }
    }
    if !state.batch.is_empty() {
        let batch = std::mem::take(&mut state.batch);
        state.publisher.publish(batch)?;
    }
    eprintln!(
        "Bedrock scan found {:?}; {} call(s) by people; {} resource(s) skipped; {} part(s) refused",
        state.counts,
        state.people,
        state.skipped,
        state.refused.len()
    );
    if state.read == 0 && !state.refused.is_empty() {
        return Err(state.refused.swap_remove(0).into());
    }
    Ok(())
}

async fn agents(state: &mut State<'_, '_>, client: &BedrockClient, region: &str) -> Result<(), ScanError> {
    let listing = client.agents(region).await;
    for summary in state.part("ListAgents", region, listing)? {
        let id = summary.id.trim().to_string();
        if id.is_empty() {
            eprintln!("WARNING Bedrock ListAgents in {region} returned an agent with no id");
            state.skipped += 1;
            continue;
        }
        let arn = format!(
            "arn:{}:bedrock:{region}:{}:agent/{id}",
            state.identity.partition, state.identity.account
        );
        let name = if summary.name.is_empty() { id.clone() } else { summary.name.clone() };
        match inventory_record(BEDROCK_AGENT, &id, &arn, &name, summary.updated, &state.identity, region) {
            None => state.skipped += 1,
            Some(record) => {
                state.count(BEDROCK_AGENT);
                state.push(record)?;
            }
        }
    }
    Ok(())
}

async fn runtimes(state: &mut State<'_, '_>, client: &BedrockClient, region: &str) -> Result<(), ScanError> {
    let listing = client.agent_runtimes(region).await;
    for summary in state.part("ListAgentRuntimes", region, listing)? {
        let id = summary.id.trim().to_string();
        let arn = summary.arn.trim().to_string();
        if id.is_empty() || arn.is_empty() {
            eprintln!("WARNING Bedrock ListAgentRuntimes in {region} returned a runtime with no id or ARN");
            state.skipped += 1;
            continue;
        }
        let name = if summary.name.is_empty() { id.clone() } else { summary.name.clone() };
        match inventory_record(AGENT_RUNTIME, &id, &arn, &name, summary.updated, &state.identity, region) {
            None => state.skipped += 1,
            Some(record) => {
                state.count(AGENT_RUNTIME);
                state.push(record)?;
            }
        }
    }
    Ok(())
}

async fn gateways(state: &mut State<'_, '_>, client: &BedrockClient, region: &str) -> Result<(), ScanError> {
    let listing = client.gateways(region).await;
    for summary in state.part("ListGateways", region, listing)? {
        let id = summary.id.trim().to_string();
        if id.is_empty() {
            eprintln!("WARNING Bedrock ListGateways in {region} returned a gateway with no id");
            state.skipped += 1;
            continue;
        }
        let arn = format!(
            "arn:{}:bedrock-agentcore:{region}:{}:gateway/{id}",
            state.identity.partition, state.identity.account
        );
        let name = if summary.name.is_empty() { id.clone() } else { summary.name.clone() };
        let Some(record) = server_record(&arn, &name, summary.updated, true) else {
            state.skipped += 1;
            continue;
        };
        state.count("gateway");
        state.push(record)?;
        // The raw id, as upstream passes `str(summary["gatewayId"])`.
        let targets = client.gateway_targets(region, &summary.id).await;
        for target in state.part("ListGatewayTargets", region, targets)? {
            let Some(kind) = target.kind.as_deref().filter(|k| !k.is_empty()) else {
                eprintln!("WARNING Bedrock ListGatewayTargets in {region} returned a target of {arn} with no type");
                state.skipped += 1;
                continue;
            };
            if kind != MCP_SERVER_TARGET {
                state.count("other_targets");
                continue;
            }
            let target_id = target.id.trim();
            if target_id.is_empty() {
                state.skipped += 1;
                continue;
            }
            let name = if target.name.is_empty() { target_id.to_string() } else { target.name.clone() };
            match server_record(&format!("{arn}/target/{target_id}"), &name, target.updated, false) {
                None => state.skipped += 1,
                Some(record) => {
                    state.count("gateway_target");
                    state.push(record)?;
                }
            }
        }
    }
    Ok(())
}

struct Caller {
    kind: &'static str,
    models: BTreeSet<String>,
    last_seen: Option<DateTime<FixedOffset>>,
}

async fn callers(
    state: &mut State<'_, '_>,
    client: &mut BedrockClient,
    region: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<(), ScanError> {
    let listing = client.model_calls(region, start, end).await;
    let calls = state.part("LookupEvents", region, listing)?;
    // `aggregate`; a BTreeMap is the Python's `sorted(..., key=arn)`.
    let mut callers: BTreeMap<String, Caller> = BTreeMap::new();
    for call in calls {
        if call.refused() {
            continue;
        }
        if person(&call) {
            state.people += 1;
            continue;
        }
        let kind = if call.caller_arn.contains(":user/") { IAM_USER } else { IAM_ROLE };
        let caller = callers
            .entry(call.caller_arn.clone())
            .or_insert(Caller { kind, models: BTreeSet::new(), last_seen: None });
        if let Some(model) = call.model_id {
            caller.models.insert(model);
        }
        if caller.last_seen.is_none_or(|seen| call.event_time > seen) {
            caller.last_seen = Some(call.event_time);
        }
    }
    for (arn, caller) in callers {
        state.count(caller.kind);
        let record = caller_record(&arn, &caller, &state.identity, region);
        state.push(record)?;
    }
    Ok(())
}

fn person(call: &ModelCall) -> bool {
    call.caller_arn.contains(SSO_ROLE_PATH) || call.caller_type == "Root" || call.caller_arn.ends_with(":root")
}

fn creation_source(identity: &Identity, region: &str, kind: &str, resource_id: &str) -> Value {
    json!({
        "vendor": VENDOR,
        "address": {
            "instance": identity.account,
            "scope": region,
            "resource_kind": kind,
            "resource_id": resource_id,
        },
        "observations": {"occurrences": [], "permissions": [], "service_names": []},
        "type": "CLOUD",
    })
}

fn caller_record(arn: &str, caller: &Caller, identity: &Identity, region: &str) -> Record {
    let models: Vec<&String> = caller.models.iter().collect();
    let short = match arn.rsplit('/').next() {
        Some(s) if !s.is_empty() => s,
        _ => arn,
    };
    let called = if models.is_empty() {
        "Bedrock".to_string()
    } else {
        models.iter().map(|m| m.as_str()).collect::<Vec<_>>().join(", ")
    };
    let mut record = json!({
        "external_id": format!("{}/{region}/{}/{arn}", identity.account, caller.kind),
        "name": format!("{short} calling {called}"),
        "last_seen": pydantic_datetime(caller.last_seen.expect("set by the first call")),
        "runs_on": "aws",
        "creation_source": creation_source(identity, region, caller.kind, arn),
    });
    if !models.is_empty() {
        record["llm_models"] = models.iter().map(|m| json!({"name": m})).collect();
    }
    Record::Agent(record)
}

fn inventory_record(
    kind: &str,
    resource_id: &str,
    external_id: &str,
    name: &str,
    updated: Option<DateTime<FixedOffset>>,
    identity: &Identity,
    region: &str,
) -> Option<Record> {
    let Some(updated) = updated else {
        eprintln!("WARNING {external_id}: Bedrock reported no update time; skipped");
        return None;
    };
    Some(Record::Agent(json!({
        "external_id": external_id,
        "name": name,
        "last_seen": pydantic_datetime(updated),
        "runs_on": "aws",
        "creation_source": creation_source(identity, region, kind, resource_id),
    })))
}

fn server_record(
    external_id: &str,
    name: &str,
    updated: Option<DateTime<FixedOffset>>,
    in_aws: bool,
) -> Option<Record> {
    let Some(updated) = updated else {
        eprintln!("WARNING {external_id}: Bedrock reported no update time; skipped");
        return None;
    };
    let mut record = json!({
        "external_id": external_id,
        "name": name,
        "last_seen": pydantic_datetime(updated),
        "detection": "registered",
    });
    if in_aws {
        record["runs_on"] = json!("aws");
    }
    Some(Record::McpServer(record))
}
