//! EC2's side of a scan. Port of `discovery/cloud/ec2/connector.py`; its module
//! docstring is the spec.
//!
//! EC2 lists the instances; Systems Manager says which it manages and holds each one's
//! custom inventory, where the collector writes the same `arthur1.` payload an MDM
//! carries. Decoding, dating and counting are `cloud::vm_inventory`'s. A source may span
//! an organization's accounts, each read through a member role; a refused account or
//! region is a denied scope and the scan goes on, unless it was refused everything.

pub mod client;

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Utc};
use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::Scan,
    py,
    scan::{self as run, Publisher, Record, ScanError},
};
use regex::Regex;
use serde_json::Value;

use crate::{
    aws_credentials::{self, EXTERNAL_ID_FIELD, ROLE_ARN_FIELD, Role, RoleSession},
    cloud::vm_inventory::{
        DENIED_PERMISSION, DENIED_UNREACHABLE, READ_FAILED, ScopeReport, VmInventoryReader, denied, named, parse_selectors,
        report_scope,
    },
    endpoint::{
        records::Device,
        scope::{DeviceScope, parse_group_names},
    },
};
use client::{Ec2Client, Ec2Error, Instance, assemble};

pub const VENDOR: &str = "aws_ec2";
pub const SENSITIVE_FIELDS: &[&str] = aws_credentials::SENSITIVE_FIELDS;
const REGIONS_FIELD: &str = "regions";
const INCLUDE_TAGS_FIELD: &str = "include_tags";
const EXCLUDE_TAGS_FIELD: &str = "exclude_tags";
const ACCOUNTS_FIELD: &str = "accounts";
const MEMBER_ROLE_NAME_FIELD: &str = "member_role_name";
const DEFAULT_MEMBER_ROLE_NAME: &str = "arthur-ai-discovery";
const ALL: &str = "all";
pub const ALLOW_DEFAULT_CREDENTIALS_ENV_VAR: &str = "ARTHUR_ENGINE_AWS_EC2_ALLOW_DEFAULT_CREDENTIALS";
const SESSION_NAME: &str = "arthur-ai-discovery";
pub const NOT_SSM_MANAGED: &str = "not-ssm-managed";
pub const UNSUPPORTED_PLATFORM: &str = "unsupported-platform";
pub const INVENTORY_INCOMPLETE: &str = "inventory-incomplete";
const TAG_KEY_MAX: usize = 128;

/// `BOOTSTRAP_REGIONS`.
fn bootstrap_for(partition: &str) -> Option<&'static str> {
    match partition {
        "aws" => Some("us-east-1"),
        "aws-us-gov" => Some("us-gov-west-1"),
        "aws-cn" => Some("cn-north-1"),
        _ => None,
    }
}

struct Settings {
    regions: Vec<String>,
    include_tags: Vec<String>,
    exclude_tags: Vec<String>,
    all_regions: bool,
    accounts: Option<Vec<String>>,
    all_accounts: bool,
    member_role_name: String,
    partition: String,
}

impl Settings {
    fn spans_accounts(&self) -> bool {
        self.all_accounts || self.accounts.is_some()
    }

    fn bootstrap_region(&self) -> String {
        bootstrap_for(&self.partition)
            .map(String::from)
            .or_else(|| self.regions.first().cloned())
            .unwrap_or_else(|| "us-east-1".into())
    }
}

/// botocore's `get_partition_for_region`, from its endpoints file's region patterns.
fn partition_for(region: &str) -> Option<&'static str> {
    const PATTERNS: [(&str, &str); 8] = [
        ("aws", r"^(us|eu|ap|sa|ca|me|af|il|mx)\-\w+\-\d+$"),
        ("aws-cn", r"^cn\-\w+\-\d+$"),
        ("aws-us-gov", r"^us\-gov\-\w+\-\d+$"),
        ("aws-iso", r"^us\-iso\-\w+\-\d+$"),
        ("aws-iso-b", r"^us\-isob\-\w+\-\d+$"),
        ("aws-iso-e", r"^eu\-isoe\-\w+\-\d+$"),
        ("aws-iso-f", r"^us\-isof\-\w+\-\d+$"),
        ("aws-eusc", r"^eusc\-(de)\-\w+\-\d+$"),
    ];
    if ["us-gov-west-1", "us-gov-east-1"].contains(&region) {
        return Some("aws-us-gov");
    }
    PATTERNS.iter().find(|(_, p)| Regex::new(p).unwrap().is_match(region)).map(|(name, _)| *name)
}

fn is_all(values: &[String]) -> bool {
    values.len() == 1 && values[0].to_lowercase() == ALL
}

/// `settings_from`.
fn settings_from(fields: &std::collections::BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let get = |k: &str| fields.get(k).map(String::as_str);
    let regions = parse_group_names(get(REGIONS_FIELD));
    if regions.is_empty() {
        return Err(ScanError::Configuration(format!(
            "EC2 source is missing required field '{REGIONS_FIELD}'. It is a source field, not a secret."
        )));
    }
    let all_regions = is_all(&regions);
    let region_name = Regex::new(aws_credentials::REGION_NAME).unwrap();
    let mut partitions: Vec<(String, &'static str)> = Vec::new();
    let mut bad = Vec::new();
    if !all_regions {
        for region in &regions {
            match region_name.is_match(region).then(|| partition_for(region)).flatten() {
                Some(p) => partitions.push((region.clone(), p)),
                None => bad.push(py::repr(region)),
            }
        }
    }
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "EC2 source's '{REGIONS_FIELD}' has value(s) that are not AWS region names: {}. A region name looks like \
             us-east-1; '{ALL}' alone scans every region each account has enabled.",
            bad.join(", ")
        )));
    }
    let distinct: BTreeSet<&str> = partitions.iter().map(|(_, p)| *p).collect();
    if distinct.len() > 1 {
        return Err(ScanError::Configuration(format!(
            "EC2 source's '{REGIONS_FIELD}' names regions in more than one AWS partition ({}). One credential reaches \
             one partition; use a source for each.",
            partitions.iter().map(|(r, p)| format!("{r}: {p}")).collect::<Vec<_>>().join(", ")
        )));
    }
    let accounts = parse_group_names(get(ACCOUNTS_FIELD));
    let all_accounts = is_all(&accounts);
    let account_id = Regex::new(r"^[0-9]{12}$").unwrap();
    let bad: Vec<String> = if all_accounts {
        Vec::new()
    } else {
        accounts.iter().filter(|a| !account_id.is_match(a)).map(|a| py::repr(a)).collect()
    };
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "EC2 source's '{ACCOUNTS_FIELD}' has value(s) that are not AWS account IDs: {}. An account ID is 12 \
             digits; '{ALL}' alone scans every active account in the organization.",
            bad.join(", ")
        )));
    }
    let role_name = Some(py::strip(get(MEMBER_ROLE_NAME_FIELD).unwrap_or_default()).to_string())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| DEFAULT_MEMBER_ROLE_NAME.into());
    if !Regex::new(r"^[\w+=,.@-]{1,64}$").unwrap().is_match(&role_name) {
        return Err(ScanError::Configuration(format!(
            "EC2 source's '{MEMBER_ROLE_NAME_FIELD}' is not an IAM role name: {}. It is the name alone, not an ARN.",
            py::repr(&role_name)
        )));
    }
    let tags = |field: &str| {
        parse_selectors(
            get(field),
            field,
            "EC2 source",
            "tag",
            |key| !key.is_empty() && key.chars().count() <= TAG_KEY_MAX,
            &format!("A tag key is 1 to {TAG_KEY_MAX} characters, and is matched exactly, case included."),
        )
    };
    Ok(Settings {
        regions: if all_regions { Vec::new() } else { regions },
        include_tags: tags(INCLUDE_TAGS_FIELD)?,
        exclude_tags: tags(EXCLUDE_TAGS_FIELD)?,
        all_regions,
        accounts: (!all_accounts && !accounts.is_empty()).then_some(accounts),
        all_accounts,
        member_role_name: role_name,
        partition: partitions.first().map_or("aws", |(_, p)| p).to_string(),
    })
}

/// Run one (source, config) of vendor `aws_ec2` to its outcome, on a runtime of its own.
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
        Ok(runtime) => runtime.block_on(self::scan(scan, &mut publisher, Utc::now())),
        Err(e) => Err(ScanError::other("RuntimeError", e.to_string())),
    };
    run::finish(publisher, result, emit_scan_outcomes)
}

/// What one scan keeps as it goes.
struct State<'p, 'a, 'm> {
    publisher: &'p mut Publisher<'a>,
    scope: DeviceScope,
    reader: VmInventoryReader<'m>,
    carried: BTreeSet<String>,
    denied: Vec<Value>,
    stopped_early: bool,
    now: DateTime<Utc>,
}

impl State<'_, '_, '_> {
    fn deny(&mut self, scope: &str, reason: &str) {
        self.denied.push(denied(scope, reason));
        self.publisher.set_denied_scopes(self.denied.clone());
    }

    fn unreadable(&mut self, device: &Device, reason: &str) {
        if let Some(coverage) = self.publisher.device_coverage_mut() {
            coverage.count_unreadable(reason, Some(device.unreadable(reason)));
        }
    }
}

/// `Ec2Connector.scan`.
pub async fn scan(scan: &Scan, publisher: &mut Publisher<'_>, now: DateTime<Utc>) -> Result<(), ScanError> {
    let settings = settings_from(&scan.source_fields)?;
    // `source_session`: an external ID meant for the member roles is not the source's.
    let mut fields = scan.source_fields.clone();
    let role_arn = py::strip(fields.get(ROLE_ARN_FIELD).map(String::as_str).unwrap_or_default()).to_string();
    if settings.spans_accounts() && role_arn.is_empty() {
        fields.remove(EXTERNAL_ID_FIELD);
    }
    let bootstrap = settings.bootstrap_region();
    let base = aws_credentials::base_config(
        &scan.credentials,
        &fields,
        "EC2 source",
        ALLOW_DEFAULT_CREDENTIALS_ENV_VAR,
        Some(&bootstrap),
    )
    .await?;
    let external_id =
        Some(py::strip(fields.get(EXTERNAL_ID_FIELD).map(String::as_str).unwrap_or_default()).to_string()).filter(|e| !e.is_empty());
    let source_role = (!role_arn.is_empty()).then(|| Role {
        arn: role_arn.clone(),
        external_id: external_id.clone(),
        session_name: SESSION_NAME.into(),
    });
    let session = RoleSession::new(base, source_role);
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;
    let own = Ec2Client { session: session.clone() };
    let scope = DeviceScope::of_pairs(&settings.include_tags, &settings.exclude_tags);
    publisher.set_device_coverage(scope.new_coverage());
    let since = (scan.lookback_hours > 0).then(|| now - Duration::hours(scan.lookback_hours));

    let mut targets: Vec<(Option<String>, Ec2Client)> = vec![(None, own.clone())];
    if settings.spans_accounts() {
        let accounts = match &settings.accounts {
            Some(accounts) => accounts.clone(),
            None => own.organization_accounts(&bootstrap).await?,
        };
        // `member_session`: the role's ARN in the base session's partition. The source's
        // external ID (kept above only when it names no role of its own) goes with it.
        let partition = session.region().as_deref().and_then(partition_for).unwrap_or("aws");
        let member_external_id = Some(py::strip(scan.source_fields.get(EXTERNAL_ID_FIELD).map(String::as_str).unwrap_or_default()).to_string())
            .filter(|e| !e.is_empty());
        targets = accounts
            .into_iter()
            .map(|account| {
                let role = Role {
                    arn: format!("arn:{partition}:iam::{account}:role/{}", settings.member_role_name),
                    external_id: member_external_id.clone(),
                    session_name: SESSION_NAME.into(),
                };
                (Some(account), Ec2Client { session: session.assume(role) })
            })
            .collect();
    }
    log::info!(
        "EC2 scan starting in {}{}, catalog {}, {} agent(s), scope: {}, using {}.",
        if settings.all_regions { "every enabled region".to_string() } else { format!("region(s) {}", settings.regions.join(", ")) },
        if settings.spans_accounts() {
            format!(" of {} account(s) through role {}", targets.len(), settings.member_role_name)
        } else {
            String::new()
        },
        matcher.catalog_sha(),
        matcher.agent_count(),
        scope.describe(),
        aws_credentials::describe_with_role(&scan.credentials, &scan.source_fields)
    );
    if settings.spans_accounts() && targets.is_empty() {
        log::warn!(
            "EC2 scan found no active account in the organization. Nothing can be read, so this is the credential's \
             view of Organizations, not a fleet without instances."
        );
    }
    let mut state = State {
        publisher,
        scope,
        reader: VmInventoryReader::new(&matcher, VENDOR, since),
        carried: BTreeSet::new(),
        denied: Vec::new(),
        stopped_early: false,
        now,
    };
    let mut scanned = 0usize;
    'accounts: for (account, client) in &targets {
        let mut regions = settings.regions.clone();
        if settings.all_regions || account.is_some() {
            let enabled = match client.enabled_regions(&bootstrap).await {
                Ok(enabled) => enabled,
                Err(e) => {
                    refused(&mut state, &settings, account.as_deref(), None, e)?;
                    continue;
                }
            };
            if settings.all_regions {
                regions = enabled;
            } else {
                regions = settings.regions.iter().filter(|r| enabled.contains(r)).cloned().collect();
                for region in settings.regions.iter().filter(|r| !enabled.contains(r)) {
                    // `_not_enabled`.
                    let scope = format!("{}/{region}", account.as_deref().unwrap_or("None"));
                    log::warn!("{scope}: not read ({DENIED_UNREACHABLE}): the account has not enabled the region");
                    state.deny(&scope, DENIED_UNREACHABLE);
                }
            }
        }
        for region in &regions {
            if let Err(e) = scan_region(&mut state, client, region).await {
                let assume = e.operation() == Some("AssumeRole");
                match e {
                    RegionError::Ec2(e) => refused(&mut state, &settings, account.as_deref(), Some(region), e)?,
                    RegionError::Scan(e) => return Err(e),
                }
                if assume {
                    break;
                }
                continue;
            }
            scanned += 1;
            if state.stopped_early {
                break 'accounts;
            }
        }
    }
    let coverage = state.publisher.device_coverage_mut().cloned().unwrap_or_default();
    if state.stopped_early {
        log::info!("EC2 scan stopped early on request after {} instance(s)", coverage.devices_read);
    }
    let denied_scopes: Vec<String> =
        state.denied.iter().map(|d| d["scope"].as_str().unwrap_or_default().to_string()).collect();
    if settings.spans_accounts() {
        log::info!(
            "EC2 scope: {} account(s); {scanned} account-region(s) read; {} refused{}",
            targets.len(),
            state.denied.len(),
            named(&denied_scopes)
        );
    }
    if !state.denied.is_empty() && scanned == 0 {
        let all_permission = state.denied.iter().all(|d| d["reason"] == DENIED_PERMISSION);
        return Err(Ec2Error::new(
            format!(
                "EC2 scan was refused every account and region it could read ({}{}). Check that role {} exists in \
                 each account and trusts this credential.",
                state.denied.len(),
                named(&denied_scopes),
                settings.member_role_name
            ),
            all_permission.then_some(403),
        )
        .into());
    }
    state.reader.log_summary(&coverage, "EC2", "instance", "ec2.md, section 06");
    report_scope(
        &state.scope,
        &coverage,
        &state.carried,
        state.stopped_early,
        &ScopeReport { provider: "EC2", noun: "instance", selector: "tag", fields: "include_tags and exclude_tags" },
    );
    if coverage.devices_in_scope > 0 && coverage.devices_decoded == 0 {
        log::warn!(
            "EC2 scan decoded 0 of {} instance(s). This reads as a clean fleet and is almost never one.",
            coverage.devices_in_scope
        );
    }
    Ok(())
}

/// What ends one region's read: the vendor's error, for `_refused` to judge, or a
/// failure no refusal explains (publishing, a record the models refuse).
enum RegionError {
    Ec2(Ec2Error),
    Scan(ScanError),
}

impl RegionError {
    fn operation(&self) -> Option<&str> {
        match self {
            RegionError::Ec2(e) => e.operation.as_deref(),
            RegionError::Scan(_) => None,
        }
    }
}

impl From<Ec2Error> for RegionError {
    fn from(e: Ec2Error) -> Self {
        RegionError::Ec2(e)
    }
}

/// `_refused`: record a refused account or region as a denied scope and go on, or
/// fail the scan with it.
fn refused(state: &mut State<'_, '_, '_>, settings: &Settings, account: Option<&str>, region: Option<&String>, e: Ec2Error) -> Result<(), ScanError> {
    let Some(account) = account.filter(|_| settings.spans_accounts()) else { return Err(e.into()) };
    if e.status == Some(401) {
        return Err(e.into());
    }
    let scope = if e.operation.as_deref() == Some("AssumeRole") {
        account.to_string()
    } else {
        match region {
            Some(region) => format!("{account}/{region}"),
            None => account.to_string(),
        }
    };
    let reason = if e.status == Some(403) { DENIED_PERMISSION } else { DENIED_UNREACHABLE };
    log::warn!("{scope}: not read ({reason}): {e}");
    state.deny(&scope, reason);
    Ok(())
}

/// `_device_for`.
fn device_for(instance: &Instance) -> Device {
    let name = instance.name();
    Device {
        device_key: instance.id.clone(),
        name: (!name.is_empty()).then(|| name.to_string()),
        platform: Some("linux".into()),
        group_ids: instance.tags.iter().map(|(k, v)| format!("{k}={v}")).collect(),
        runs_on: "aws",
        address_scope: Some(format!("{}/{}", instance.account, instance.region)),
        ..Default::default()
    }
}

/// `_scan_region`: one account's region, instance by instance.
async fn scan_region(state: &mut State<'_, '_, '_>, client: &Ec2Client, region: &str) -> Result<(), RegionError> {
    let managed = client.managed_instance_ids(region).await?;
    let mut token: Option<String> = None;
    loop {
        let (instances, next) = client.instances_page(region, token.take()).await?;
        for instance in &instances {
            let mut device = device_for(instance);
            state.carried.extend(device.group_ids.iter().cloned());
            let admitted = match state.publisher.device_coverage_mut() {
                Some(coverage) => state.scope.admit(&device, coverage),
                None => true,
            };
            if admitted {
                read_instance(state, client, region, &managed, instance, &mut device).await?;
            }
            if state.publisher.should_stop() {
                state.stopped_early = true;
                return Ok(());
            }
        }
        match next {
            Some(t) => token = Some(t),
            None => return Ok(()),
        }
    }
}

async fn read_instance(
    state: &mut State<'_, '_, '_>,
    client: &Ec2Client,
    region: &str,
    managed: &std::collections::HashSet<String>,
    instance: &Instance,
    device: &mut Device,
) -> Result<(), RegionError> {
    if instance.windows {
        state.unreadable(device, UNSUPPORTED_PLATFORM);
        return Ok(());
    }
    let running = instance.state == "running";
    if running && !managed.contains(&instance.id) {
        state.unreadable(device, NOT_SSM_MANAGED);
        return Ok(());
    }
    let inventory = match client.inventory(region, &instance.id).await {
        Ok(inventory) => inventory,
        Err(e) if matches!(e.status, Some(401 | 403)) => return Err(e.into()),
        Err(e) if e.code.as_deref() == Some("InvalidInstanceId") => {
            state.unreadable(device, NOT_SSM_MANAGED);
            return Ok(());
        }
        Err(e) => {
            log::warn!("{}: inventory not read ({e})", instance.id);
            state.unreadable(device, READ_FAILED);
            return Ok(());
        }
    };
    let (attributes, problem) = assemble(inventory.as_deref().unwrap_or_default());
    if let Some(problem) = problem {
        log::warn!("{}: inventory not usable ({problem})", instance.id);
        state.unreadable(device, INVENTORY_INCOMPLETE);
        return Ok(());
    }
    device.attributes = attributes;
    let now = state.now;
    let Some(coverage) = state.publisher.device_coverage_mut() else { return Ok(()) };
    let records = state
        .reader
        .read(coverage, device, (!running).then_some(instance.state.as_str()), now)
        .map_err(RegionError::Scan)?;
    if !records.is_empty() {
        state.publisher.publish(records.into_iter().map(Record::Agent).collect()).map_err(RegionError::Scan)?;
    }
    Ok(())
}
