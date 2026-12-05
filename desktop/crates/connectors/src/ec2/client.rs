//! Reading instances and their inventory out of EC2 and Systems Manager. Port of
//! `discovery/cloud/ec2/client.py`; its module docstring is the spec.
//!
//! Each VM's collector writes its payload as SSM custom inventory
//! (`Custom:ArthurAIDiscovery`), cut into parts: one entry per (key, part), each naming
//! the part's number, the count and the sha256 of the whole value. `assemble` puts them
//! back together and refuses anything that does not add up.

use std::collections::{BTreeMap, HashMap, HashSet};

use aws_config::{Region, SdkConfig};
use aws_smithy_types::error::metadata::ProvideErrorMetadata;
use deckard_core::{py, scan::ScanError};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::aws_credentials::{AssumeRoleError, RoleSession};

pub const TYPE_NAME: &str = "Custom:ArthurAIDiscovery";
pub const NAMESPACE: &str = "arthur/";
pub const REQUIRED_KEYS: [&str; 2] = ["inventory", "status"];
pub const MAX_VALUE_LENGTH: usize = 262_144;
pub const PART_LENGTH: usize = 4096;
pub const MAX_PARTS: i64 = MAX_VALUE_LENGTH.div_ceil(PART_LENGTH) as i64;
pub const PAGE_SIZE: i32 = 50;
pub const LISTED_STATES: [&str; 4] = ["pending", "running", "stopping", "stopped"];

const REFUSED_CODES: &[&str] = &[
    "AuthFailure",
    "ExpiredToken",
    "ExpiredTokenException",
    "IncompleteSignature",
    "InvalidClientTokenId",
    "SignatureDoesNotMatch",
    "UnrecognizedClientException",
];
const DENIED_CODES: &[&str] = &["AccessDenied", "AccessDeniedException", "OptInRequired", "UnauthorizedOperation"];

/// `Ec2Error`, or the configuration error for a session with no credentials at all.
#[derive(Debug, Clone)]
pub struct Ec2Error {
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<String>,
    pub operation: Option<String>,
    pub configuration: bool,
}

impl From<Ec2Error> for ScanError {
    fn from(e: Ec2Error) -> Self {
        if e.configuration {
            return ScanError::Configuration(e.message);
        }
        ScanError::Vendor { kind: "Ec2Error", message: e.message, status: e.status, code: e.code }
    }
}

impl std::fmt::Display for Ec2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl Ec2Error {
    pub fn new(message: String, status: Option<u16>) -> Self {
        Ec2Error { message, status, code: None, operation: None, configuration: false }
    }
}

/// One instance as the listing returned it.
#[derive(Debug, Clone)]
pub struct Instance {
    pub region: String,
    pub account: String,
    pub id: String,
    pub state: String,
    pub windows: bool,
    /// In the order the listing gave them.
    pub tags: Vec<(String, String)>,
}

impl Instance {
    pub fn name(&self) -> &str {
        self.tags.iter().rev().find(|(k, _)| k == "Name").map_or("", |(_, v)| v)
    }
}

/// `Ec2Client`: one account's calls, through its session.
#[derive(Clone)]
pub struct Ec2Client {
    pub session: RoleSession,
}

/// A client error as `_error` reads it: code, message and status, labelled by the call.
fn client_error(label: &str, operation: &str, region: &str, code: String, message: &str) -> Ec2Error {
    let message: String = message.trim().chars().take(300).collect();
    let status = if REFUSED_CODES.contains(&code.as_str()) {
        Some(401)
    } else if DENIED_CODES.contains(&code.as_str()) {
        Some(403)
    } else {
        None
    };
    Ec2Error {
        message: format!(
            "{label} {operation} in {region} failed: {code}{}",
            if message.is_empty() { String::new() } else { format!(": {message}") }
        ),
        status,
        code: (!code.is_empty()).then_some(code),
        operation: Some(operation.to_string()),
        configuration: false,
    }
}

fn unreachable(service: &str, region: &str, detail: &str) -> Ec2Error {
    Ec2Error::new(
        format!(
            "{} in {region} could not be reached: {detail}. Check that the region exists and is enabled for the account.",
            service.to_uppercase()
        ),
        None,
    )
}

/// `_error` for an SDK failure.
fn error<E, R>(service: &str, operation: &str, region: &str, e: aws_smithy_runtime_api::client::result::SdkError<E, R>) -> Ec2Error
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    use aws_smithy_runtime_api::client::result::SdkError;
    match &e {
        SdkError::ServiceError(context) => {
            let err = context.err();
            client_error(&service.to_uppercase(), operation, region, err.code().unwrap_or_default().to_string(), err.message().unwrap_or_default())
        }
        _ => {
            let detail = aws_smithy_types::error::display::DisplayErrorContext(&e).to_string();
            if detail.contains("no credentials") || detail.contains("CredentialsNotLoaded") {
                return Ec2Error {
                    configuration: true,
                    ..Ec2Error::new(
                        format!(
                            "EC2 source has no usable AWS credentials (Unable to locate credentials). Set the source's \
                             access key, or give this engine credentials of its own."
                        ),
                        None,
                    )
                };
            }
            unreachable(service, region, &detail)
        }
    }
}

impl Ec2Client {
    /// The session's config for a call in `region`: a role assumed now, if it is due,
    /// fails as that call (`STS AssumeRole in <region> failed: ...`).
    async fn config(&self, service: &str, region: &str) -> Result<SdkConfig, Ec2Error> {
        self.session.config().await.map_err(|e| match e {
            AssumeRoleError::Service { code, message } => client_error("STS", "AssumeRole", region, code, &message),
            AssumeRoleError::Unreachable(detail) => unreachable(service, region, &detail),
        })
    }

    async fn ec2(&self, region: &str) -> Result<aws_sdk_ec2::Client, Ec2Error> {
        let config = self.config("ec2", region).await?;
        Ok(aws_sdk_ec2::Client::from_conf(
            aws_sdk_ec2::config::Builder::from(&config).region(Region::new(region.to_string())).build(),
        ))
    }

    async fn ssm(&self, region: &str) -> Result<aws_sdk_ssm::Client, Ec2Error> {
        let config = self.config("ssm", region).await?;
        Ok(aws_sdk_ssm::Client::from_conf(
            aws_sdk_ssm::config::Builder::from(&config).region(Region::new(region.to_string())).build(),
        ))
    }

    /// One page of `describe_instances` in the listed states: its instances and the
    /// next page's token.
    pub async fn instances_page(&self, region: &str, token: Option<String>) -> Result<(Vec<Instance>, Option<String>), Ec2Error> {
        use aws_sdk_ec2::types::Filter;
        let ec2 = self.ec2(region).await?;
        let filter = Filter::builder()
            .name("instance-state-name")
            .set_values(Some(LISTED_STATES.iter().map(|s| s.to_string()).collect()))
            .build();
        let page = ec2
            .describe_instances()
            .filters(filter)
            .set_next_token(token)
            .send()
            .await
            .map_err(|e| error("ec2", "DescribeInstances", region, e))?;
        let mut out = Vec::new();
        for reservation in page.reservations() {
            let account = reservation.owner_id().unwrap_or_default().to_string();
            for raw in reservation.instances() {
                out.push(Instance {
                    region: region.to_string(),
                    account: account.clone(),
                    id: raw.instance_id().unwrap_or_default().to_string(),
                    state: raw.state().and_then(|s| s.name()).map(|n| n.as_str().to_string()).unwrap_or_default(),
                    windows: raw.platform().is_some_and(|p| p.as_str().to_lowercase() == "windows"),
                    tags: raw
                        .tags()
                        .iter()
                        .filter_map(|t| t.key().filter(|k| !k.is_empty()).map(|k| (k.to_string(), t.value().unwrap_or_default().to_string())))
                        .collect(),
                });
            }
        }
        Ok((out, page.next_token().filter(|t| !t.is_empty()).map(String::from)))
    }

    /// `enabled_regions`: the regions the account has enabled, sorted.
    pub async fn enabled_regions(&self, ask_in: &str) -> Result<Vec<String>, Ec2Error> {
        let ec2 = self.ec2(ask_in).await?;
        let body = ec2
            .describe_regions()
            .all_regions(false)
            .send()
            .await
            .map_err(|e| error("ec2", "DescribeRegions", ask_in, e))?;
        let mut regions: Vec<String> =
            body.regions().iter().filter_map(|r| r.region_name().filter(|n| !n.is_empty()).map(String::from)).collect();
        regions.sort();
        Ok(regions)
    }

    /// `organization_accounts`: every active account in the organization.
    pub async fn organization_accounts(&self, ask_in: &str) -> Result<Vec<String>, Ec2Error> {
        let config = self.config("organizations", ask_in).await?;
        let org = aws_sdk_organizations::Client::from_conf(
            aws_sdk_organizations::config::Builder::from(&config).region(Region::new(ask_in.to_string())).build(),
        );
        let mut accounts = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = org
                .list_accounts()
                .set_next_token(token.take())
                .send()
                .await
                .map_err(|e| error("organizations", "ListAccounts", ask_in, e))?;
            for account in page.accounts() {
                if account.status().is_some_and(|s| s.as_str() == "ACTIVE")
                    && let Some(id) = account.id().filter(|i| !i.is_empty())
                {
                    accounts.push(id.to_string());
                }
            }
            match page.next_token().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(accounts),
            }
        }
    }

    /// `managed_instance_ids`: the instances SSM manages in the region.
    pub async fn managed_instance_ids(&self, region: &str) -> Result<HashSet<String>, Ec2Error> {
        use aws_sdk_ssm::types::InstanceInformationStringFilter;
        let ssm = self.ssm(region).await?;
        let filter = InstanceInformationStringFilter::builder()
            .key("ResourceType")
            .values("EC2Instance")
            .build()
            .expect("key and values are set");
        let mut ids = HashSet::new();
        let mut token: Option<String> = None;
        loop {
            let page = ssm
                .describe_instance_information()
                .filters(filter.clone())
                .max_results(PAGE_SIZE)
                .set_next_token(token.take())
                .send()
                .await
                .map_err(|e| error("ssm", "DescribeInstanceInformation", region, e))?;
            ids.extend(page.instance_information_list().iter().map(|i| i.instance_id().unwrap_or_default().to_string()));
            match page.next_token().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(ids),
            }
        }
    }

    /// `inventory`: the instance's custom inventory entries, or None when it has none.
    pub async fn inventory(&self, region: &str, instance_id: &str) -> Result<Option<Vec<HashMap<String, String>>>, Ec2Error> {
        let ssm = self.ssm(region).await?;
        let mut entries = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page = match ssm
                .list_inventory_entries()
                .instance_id(instance_id)
                .type_name(TYPE_NAME)
                .max_results(PAGE_SIZE)
                .set_next_token(token.take())
                .send()
                .await
            {
                Ok(page) => page,
                Err(e) => {
                    let e = error("ssm", "ListInventoryEntries", region, e);
                    if e.code.as_deref() == Some("InvalidTypeNameException") {
                        return Ok(None);
                    }
                    return Err(e);
                }
            };
            entries.extend(page.entries().iter().cloned());
            match page.next_token().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => break,
            }
        }
        Ok((!entries.is_empty()).then_some(entries))
    }
}

/// `int(str(value or ''))`, as far as an entry's numbers go.
fn py_int(value: Option<&String>) -> Option<i64> {
    py::strip(value.map(String::as_str).unwrap_or_default()).parse().ok()
}

static KEY_NAME: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_-]{0,31}$").unwrap());

/// `assemble`: the `arthur/` values the entries carry, or why they cannot be trusted.
pub fn assemble(entries: &[HashMap<String, String>]) -> (Vec<(String, Option<String>)>, Option<String>) {
    if entries.is_empty() {
        return (Vec::new(), None);
    }
    let mut parts: Vec<(String, BTreeMap<i64, String>)> = Vec::new();
    let mut declared: HashMap<String, (i64, String)> = HashMap::new();
    for entry in entries {
        let key = entry.get("Key").cloned().unwrap_or_default();
        // `re.match` with `$`: a trailing newline still matches.
        if !KEY_NAME.is_match(key.strip_suffix('\n').unwrap_or(&key)) {
            let shown: String = key.chars().take(40).collect();
            return (Vec::new(), Some(format!("an entry names no usable key ({})", py::repr(&shown))));
        }
        let (Some(part), Some(count)) = (py_int(entry.get("Part")), py_int(entry.get("Parts"))) else {
            return (Vec::new(), Some(format!("{key}: an entry's part number or count is not a number")));
        };
        let digest = entry.get("Sha256").cloned().unwrap_or_default().to_lowercase();
        if count > MAX_PARTS {
            return (
                Vec::new(),
                Some(format!(
                    "{key}: {count} parts, more than the {MAX_PARTS} a value within the collector's budget is cut into"
                )),
            );
        }
        if !(1 <= part && part <= count) {
            return (Vec::new(), Some(format!("{key}: part {part} of {count} is out of range")));
        }
        if *declared.entry(key.clone()).or_insert((count, digest.clone())) != (count, digest) {
            return (Vec::new(), Some(format!("{key}: its parts disagree about the count or the sha256")));
        }
        let pieces = match parts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, p)) => p,
            None => {
                parts.push((key.clone(), BTreeMap::new()));
                &mut parts.last_mut().unwrap().1
            }
        };
        if pieces.contains_key(&part) {
            return (Vec::new(), Some(format!("{key}: part {part} arrived twice")));
        }
        pieces.insert(part, entry.get("Value").cloned().unwrap_or_default());
    }
    let absent: Vec<&str> = REQUIRED_KEYS.iter().copied().filter(|k| !parts.iter().any(|(p, _)| p == k)).collect();
    if !absent.is_empty() {
        return (Vec::new(), Some(format!("no part of {} arrived beside the rest", absent.join(" or "))));
    }
    let mut values = Vec::new();
    for (key, pieces) in &parts {
        let (count, digest) = &declared[key];
        if pieces.len() as i64 != *count {
            let missing: Vec<i64> = (1..=*count).filter(|i| !pieces.contains_key(i)).collect();
            return (Vec::new(), Some(format!("{key}: {} of {count} part(s) missing (first: {})", missing.len(), missing[0])));
        }
        let value: String = pieces.values().cloned().collect();
        let length = value.chars().count();
        if length > MAX_VALUE_LENGTH {
            return (
                Vec::new(),
                Some(format!("{key}: {length} characters, over the collector's 262,144-character budget")),
            );
        }
        let hash = Sha256::digest(value.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
        if hash != *digest {
            return (Vec::new(), Some(format!("{key}: the parts do not hash to the sha256 they carry")));
        }
        values.push((format!("{NAMESPACE}{key}"), Some(value)));
    }
    (values, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, part: &str, parts: &str, sha: &str, value: &str) -> HashMap<String, String> {
        HashMap::from([
            ("Key".into(), key.into()),
            ("Part".into(), part.into()),
            ("Parts".into(), parts.into()),
            ("Sha256".into(), sha.into()),
            ("Value".into(), value.into()),
        ])
    }

    #[test]
    fn parts_are_put_back_together() {
        let sha = |s: &str| Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let ok = [
            entry("inventory", "2", "2", &sha("abcd"), "cd"),
            entry("status", "1", "1", &sha("ok"), "ok"),
            entry("inventory", "1", "2", &sha("abcd"), "ab"),
        ];
        let (values, problem) = assemble(&ok);
        assert!(problem.is_none(), "{problem:?}");
        assert_eq!(values[0], ("arthur/inventory".to_string(), Some("abcd".to_string())));
        let (_, problem) = assemble(&ok[..2]);
        assert_eq!(problem.unwrap(), "inventory: 1 of 2 part(s) missing (first: 1)");
        let (_, problem) = assemble(&[entry("status", "1", "1", "00", "ok"), entry("inventory", "1", "1", "00", "x")]);
        assert_eq!(problem.unwrap(), "status: the parts do not hash to the sha256 they carry");
        let (_, problem) = assemble(&[entry("Bad", "1", "1", "00", "ok")]);
        assert_eq!(problem.unwrap(), "an entry names no usable key ('Bad')");
    }
}
