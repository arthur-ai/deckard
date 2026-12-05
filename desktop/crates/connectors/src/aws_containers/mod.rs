//! ECS and EKS's side of a scan: container runtime inventory. Port of
//! `discovery/cloud/aws_containers/connector.py`; its module docstring is the spec.
//!
//! Lists every ECS service, every ECS task no service owns and every EKS workload in the
//! configured regions of one account, and reports those whose image is an agent's in
//! the catalog, whose IAM role called a Bedrock model (read from CloudTrail here, with
//! `aws_bedrock`'s client), or every one with `report_all_workloads`. A refused part is a
//! denied scope and the scan goes on; only a refused credential ends it, and a scan that
//! could list no workload fails with what refused it.

mod client;
mod workloads;

pub use workloads::match_images;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde_json::{Value, json};

use client::{AwsError, Client, Fail};
use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::{isoformat_utc, pydantic_datetime},
};
use workloads::{ClusterIdentity, Selected, Workload};

use crate::aws_bedrock::client::{BedrockClient, BedrockError, ModelCall};
use crate::aws_credentials;
use crate::kube::{self, Failure, Flavour, Kube, KubeError, K8S_KINDS};

pub const VENDOR: &str = "aws_containers";
pub const SENSITIVE_FIELDS: &[&str] = aws_credentials::SENSITIVE_FIELDS;
const REGIONS_FIELD: &str = "regions";
const READ_CLOUDTRAIL_FIELD: &str = "read_cloudtrail";
const REPORT_ALL_FIELD: &str = "report_all_workloads";
pub const ALLOW_DEFAULT_CREDENTIALS_ENV_VAR: &str = "ARTHUR_ENGINE_AWS_CONTAINERS_ALLOW_DEFAULT_CREDENTIALS";
const DEFAULT_CLOUDTRAIL_LOOKBACK_DAYS: i64 = 7;
const BATCH_SIZE: usize = 100;
const REGION_NOT_ENABLED_CODES: &[&str] = &["InvalidClientTokenId", "UnrecognizedClientException"];
const LISTABLE_CLUSTER_STATUSES: &[&str] = &["ACTIVE", "UPDATING"];
const SSO_ROLE_PATH: &str = "/aws-reserved/sso.amazonaws.com/";
const DENIED_PERMISSION: &str = "permission_denied";
const DENIED_UNREACHABLE: &str = "unreachable";

struct Settings {
    regions: Vec<String>,
    read_cloudtrail: bool,
    report_all_workloads: bool,
}

/// `parse_group_names`: comma-separated, trimmed, de-duplicated in order.
fn parse_names(value: Option<&String>) -> Vec<String> {
    kube::dedupe(value.map(String::as_str).unwrap_or("").split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string))
}

/// `settings_from`.
fn settings_from(fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let regions = parse_names(fields.get(REGIONS_FIELD));
    if regions.is_empty() {
        return Err(ScanError::Configuration(format!(
            "ECS and EKS source is missing required field '{REGIONS_FIELD}'. It is a source field, not a secret."
        )));
    }
    let pattern = Regex::new(aws_credentials::REGION_NAME).unwrap();
    let bad: Vec<String> =
        regions.iter().filter(|r| !pattern.is_match(r)).map(|r| deckard_core::py::repr(r)).collect();
    if !bad.is_empty() {
        return Err(ScanError::Configuration(format!(
            "ECS and EKS source's '{REGIONS_FIELD}' has value(s) that are not AWS regions: {}. Use names such as \
             us-east-1.",
            bad.join(", ")
        )));
    }
    Ok(Settings {
        regions,
        read_cloudtrail: flag(fields, READ_CLOUDTRAIL_FIELD, true)?,
        report_all_workloads: flag(fields, REPORT_ALL_FIELD, false)?,
    })
}

/// `_flag`.
fn flag(fields: &BTreeMap<String, String>, name: &str, default: bool) -> Result<bool, ScanError> {
    let raw = deckard_core::py::strip(fields.get(name).map(String::as_str).unwrap_or_default()).to_lowercase();
    match raw.as_str() {
        "" => Ok(default),
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(ScanError::Configuration(format!("ECS and EKS source's '{name}' must be true or false."))),
    }
}

/// Run one (source, config) of vendor `aws_containers` to its outcome, on a runtime of
/// its own (the AWS SDK is async). Call it outside any tokio runtime.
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
    let mut denied: Vec<(String, &'static str)> = Vec::new();
    let result = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(self::scan(scan, &mut publisher, &mut denied, should_stop)),
        Err(e) => Err(ScanError::other("RuntimeError", e.to_string())),
    };
    // `ReportsDeniedScopes`, read however the scan ended.
    publisher.set_denied_scopes(denied.iter().map(|(scope, reason)| json!({"scope": scope, "reason": reason})).collect());
    run::finish(publisher, result, emit_scan_outcomes)
}

/// What a refused part is: AWS's answer, or a cluster's Kubernetes API.
enum Refusal {
    Aws(AwsError),
    Bedrock(BedrockError),
    Kube(KubeError),
}

impl Refusal {
    fn status(&self) -> Option<u16> {
        match self {
            Refusal::Aws(e) => e.status,
            Refusal::Bedrock(e) => e.status,
            Refusal::Kube(e) => e.status,
        }
    }

    fn message(&self) -> &str {
        match self {
            Refusal::Aws(e) => &e.message,
            Refusal::Bedrock(e) => &e.message,
            Refusal::Kube(e) => &e.message,
        }
    }
}

/// Why the listing stopped short of the end.
enum Stop {
    /// `ScanStopped`: not a failure.
    Requested,
    /// A refused credential, which ends the scan.
    Failed(ScanError),
}

impl From<ScanError> for Stop {
    fn from(e: ScanError) -> Self {
        Stop::Failed(e)
    }
}

/// `_Scan`: one scan's reading of each region and cluster, and its tallies.
struct Reading<'c, 'd> {
    client: &'c Client<'c>,
    account: String,
    identity_region: String,
    denied: &'d mut Vec<(String, &'static str)>,
    listed: usize,
    first_refusal: Option<String>,
    counts: HashMap<&'static str, usize>,
    task_definitions: BTreeMap<String, workloads::TaskDefinition>,
    should_stop: &'c dyn Fn() -> bool,
}

impl Reading<'_, '_> {
    /// `_is_credential`.
    fn is_credential(&self, status: Option<u16>, code: Option<&str>, region: &str) -> bool {
        status == Some(401) && (region == self.identity_region || !code.is_some_and(|c| REGION_NOT_ENABLED_CODES.contains(&c)))
    }

    /// An AWS failure: the scan's end if the credential's, else a refused scope.
    fn aws(&mut self, fail: Fail, region: &str, scope: &str) -> Result<(), Stop> {
        match fail {
            Fail::Stopped => Err(Stop::Requested),
            Fail::Aws(e) if self.is_credential(e.status, e.code.as_deref(), region) => Err(Stop::Failed(e.into())),
            Fail::Aws(e) => {
                self.refuse(scope, Refusal::Aws(e), false);
                Ok(())
            }
        }
    }

    /// `_refuse`.
    fn refuse(&mut self, scope: &str, error: Refusal, kubernetes: bool) {
        let status = error.status();
        if kubernetes && !matches!(status, None | Some(401) | Some(403)) {
            log::warn!("{scope}: not read: {}", error.message());
            return;
        }
        let reason = if matches!(status, Some(401) | Some(403)) { DENIED_PERMISSION } else { DENIED_UNREACHABLE };
        self.denied.push((scope.to_string(), reason));
        if self.first_refusal.is_none() {
            self.first_refusal = Some(error.message().to_string());
        }
        let hint = if kubernetes && matches!(status, Some(401) | Some(403)) {
            " -- give this source's identity an EKS access entry with AmazonEKSViewPolicy on the cluster"
        } else {
            ""
        };
        log::warn!("{scope}: not read ({reason}): {}{hint}", error.message());
    }

    /// `ai_roles`: `role_key` -> the models it was allowed to call, across every region.
    async fn ai_roles(
        &mut self,
        bedrock: &mut BedrockClient,
        regions: &[String],
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<HashMap<String, BTreeSet<String>>, Stop> {
        let mut models: HashMap<String, BTreeSet<String>> = HashMap::new();
        for region in regions {
            if (self.should_stop)() {
                return Err(Stop::Requested);
            }
            let (calls, failure) = bedrock.model_calls(region, start, end).await;
            if let Some(e) = failure {
                if self.is_credential(e.status, e.code.as_deref(), region) {
                    return Err(Stop::Failed(e.into()));
                }
                let scope = format!("{}/{region}/cloudtrail", self.account);
                self.refuse(&scope, Refusal::Bedrock(e), false);
                continue;
            }
            let (callers, events, denied) = aggregate(&calls);
            *self.counts.entry("model_call_events").or_default() += events;
            *self.counts.entry("refused_model_calls").or_default() += denied;
            for (arn, called) in callers {
                models.entry(workloads::role_key(&arn)).or_default().extend(called);
            }
        }
        self.counts.insert("ai_roles", models.len());
        Ok(models)
    }

    // --- ECS ----------------------------------------------------------------------

    async fn ecs(&mut self, region: &str) -> Result<Vec<Workload>, Stop> {
        let clusters = match self.client.ecs_clusters(region).await {
            Ok(c) => c,
            Err(e) => {
                let scope = format!("{}/{region}/ecs", self.account);
                self.aws(e, region, &scope)?;
                return Ok(Vec::new());
            }
        };
        if clusters.is_empty() {
            self.listed += 1;
        }
        let mut out = Vec::new();
        for arn in clusters {
            let cluster = arn.rsplit('/').next().unwrap_or_default().to_string();
            match self.ecs_cluster(region, &arn, &cluster).await {
                Ok(found) => out.extend(found),
                Err(e) => {
                    let scope = format!("{}/{region}/ecs/{cluster}", self.account);
                    self.aws(e, region, &scope)?;
                }
            }
        }
        Ok(out)
    }

    async fn ecs_cluster(&mut self, region: &str, arn: &str, cluster: &str) -> Result<Vec<Workload>, Fail> {
        let services: Vec<workloads::Service> = self
            .client
            .ecs_services(region, arn)
            .await?
            .into_iter()
            .filter(|s| (if s.status.is_empty() { "ACTIVE" } else { s.status.as_str() }) != "INACTIVE")
            .collect();
        let tasks = self.client.ecs_tasks(region, arn).await?;
        let mut definition_arns: BTreeSet<String> = BTreeSet::new();
        for s in &services {
            definition_arns.extend(s.deployments.iter().map(|d| d.task_definition.clone()).filter(|a| !a.is_empty()));
            if !s.task_definition.is_empty() {
                definition_arns.insert(s.task_definition.clone());
            }
        }
        definition_arns.extend(tasks.iter().map(|t| t.task_definition_arn.clone()).filter(|a| !a.is_empty()));
        let mut definitions = BTreeMap::new();
        for a in definition_arns {
            if !self.task_definitions.contains_key(&a) {
                let definition = self.client.task_definition(region, &a).await?;
                self.task_definitions.insert(a.clone(), definition);
            }
            definitions.insert(a.clone(), self.task_definitions[&a].clone());
        }

        let mut by_service: HashMap<&str, Vec<&workloads::Task>> = HashMap::new();
        let mut by_group: BTreeMap<String, Vec<&workloads::Task>> = BTreeMap::new();
        for task in &tasks {
            match workloads::service_name_of(task) {
                Some(owner) => by_service.entry(owner).or_default().push(task),
                None => by_group.entry(workloads::task_group_of(task)).or_default().push(task),
            }
        }
        let mut out = Vec::new();
        for service in &services {
            let service_tasks = by_service.get(service.name.as_str()).cloned().unwrap_or_default();
            let roles = self.instance_roles(region, arn, &service_tasks, &definitions).await?;
            if let Some(w) = workloads::ecs_service_workload(
                &self.account,
                region,
                cluster,
                service,
                &definitions,
                &service_tasks,
                &roles,
            ) {
                out.push(w);
            }
        }
        for (group, group_tasks) in &by_group {
            let roles = self.instance_roles(region, arn, group_tasks, &definitions).await?;
            out.push(workloads::ecs_task_group_workload(&self.account, region, cluster, group, group_tasks, &definitions, &roles));
        }
        self.listed += 1;
        Ok(out)
    }

    /// `_instance_roles`.
    async fn instance_roles(
        &mut self,
        region: &str,
        cluster_arn: &str,
        tasks: &[&workloads::Task],
        definitions: &BTreeMap<String, workloads::TaskDefinition>,
    ) -> Result<Vec<String>, Fail> {
        let instances: Vec<String> = tasks
            .iter()
            .filter(|t| {
                !t.container_instance_arn.is_empty()
                    && t.override_role.is_empty()
                    && definitions.get(&t.task_definition_arn).is_none_or(|d| d.task_role_arn.is_empty())
            })
            .map(|t| t.container_instance_arn.clone())
            .collect();
        if instances.is_empty() {
            return Ok(Vec::new());
        }
        match self.client.container_instance_roles(region, cluster_arn, &instances).await {
            Ok(roles) => Ok(roles),
            Err(Fail::Aws(e)) if !self.is_credential(e.status, e.code.as_deref(), region) => {
                log::warn!(
                    "The role of the EC2 instances behind {cluster_arn} could not be read ({}); its tasks without a \
                     task role are reported without one",
                    e.message
                );
                Ok(Vec::new())
            }
            Err(e) => Err(e),
        }
    }

    // --- EKS ----------------------------------------------------------------------

    async fn eks(&mut self, region: &str) -> Result<Vec<Workload>, Stop> {
        let names = match self.client.eks_clusters(region).await {
            Ok(n) => n,
            Err(e) => {
                let scope = format!("{}/{region}/eks", self.account);
                self.aws(e, region, &scope)?;
                return Ok(Vec::new());
            }
        };
        if names.is_empty() {
            self.listed += 1;
        }
        let mut out = Vec::new();
        for name in names {
            let scope = format!("{}/{region}/eks/{name}", self.account);
            let cluster = match self.client.eks_cluster(region, &name).await {
                Ok(c) => c,
                Err(e) => {
                    self.aws(e, region, &scope)?;
                    continue;
                }
            };
            let status = kube::text(&cluster, "status");
            let status = if status.is_empty() { "ACTIVE".to_string() } else { status };
            if !LISTABLE_CLUSTER_STATUSES.contains(&status.as_str()) {
                log::info!("EKS cluster {scope} is {status}; not listed");
                continue;
            }
            let pod_identity = self
                .optional(self.client.pod_identity_roles(region, &name).await, &format!("Pod Identity associations of {scope}"), region)?
                .into_iter()
                .collect();
            let node_roles = self.optional(self.client.node_roles(region, &name).await, &format!("Node group roles of {scope}"), region)?;
            let fargate_selectors =
                self.optional(self.client.fargate_selectors(region, &name).await, &format!("Fargate profiles of {scope}"), region)?;
            let identity = ClusterIdentity { irsa: HashMap::new(), pod_identity, node_roles, fargate_selectors };
            match self.eks_cluster(region, &cluster, identity).await {
                Ok(found) => {
                    out.extend(found);
                    self.listed += 1;
                }
                Err(Failure::Stopped) => return Err(Stop::Requested),
                Err(Failure::Error(e)) => self.refuse(&scope, Refusal::Kube(e), true),
            }
        }
        Ok(out)
    }

    /// `_optional`: a read whose refusal costs the records some identity.
    fn optional<T: Default>(&self, read: Result<T, Fail>, what: &str, region: &str) -> Result<T, Stop> {
        match read {
            Ok(v) => Ok(v),
            Err(Fail::Stopped) => Err(Stop::Requested),
            Err(Fail::Aws(e)) if self.is_credential(e.status, e.code.as_deref(), region) => Err(Stop::Failed(e.into())),
            Err(Fail::Aws(e)) => {
                log::warn!("{what} not read ({}); roles from it are missing", e.message);
                Ok(T::default())
            }
        }
    }

    /// `_eks_cluster`, through `client.kubernetes`.
    async fn eks_cluster(&mut self, region: &str, cluster: &Value, identity: ClusterIdentity) -> Result<Vec<Workload>, Failure> {
        let endpoint = kube::text(cluster, "endpoint");
        let ca_b64 = kube::get(cluster, "certificateAuthority").map(|c| kube::text(c, "data")).unwrap_or_default();
        if endpoint.is_empty() || ca_b64.is_empty() {
            return Err(KubeError { message: "EKS returned no endpoint or cluster CA".into(), status: None }.into());
        }
        let ca = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &ca_b64)
            .map_err(|_| KubeError { message: "EKS returned a cluster CA that is not base64".into(), status: None })?;
        let name = kube::text(cluster, "name");
        let kube = Kube::new(endpoint.trim_end_matches('/').to_string(), &ca, Flavour::Eks)
            .map_err(|e| KubeError { message: e, status: None })?;
        let signer = self.client.identity().await?;
        let client = self.client;
        let mut token = |_| client.token(&signer, region, &name).map_err(Failure::from);
        let stop = self.should_stop;

        let accounts = kube.items("/api/v1/serviceaccounts", &mut token, stop)?;
        let identity = ClusterIdentity { irsa: workloads::irsa_annotations(&accounts), ..identity };
        let replicasets = match kube.items("/apis/apps/v1/replicasets", &mut token, stop) {
            Ok(rs) => Some(kube::deployment_replicasets(&rs)),
            Err(Failure::Stopped) => return Err(Failure::Stopped),
            Err(Failure::Error(e)) => {
                log::warn!(
                    "ReplicaSets of EKS cluster {name} not read ({}); pods of a ReplicaSet a custom controller owns are \
                     folded into it and not reported",
                    e.message
                );
                None
            }
        };
        let mut found = Vec::new();
        for (path, kind, asset_kind) in K8S_KINDS {
            for raw in kube.items(path, &mut token, stop)? {
                if let Some(w) = workloads::eks_workload(
                    &self.account,
                    region,
                    cluster,
                    &identity,
                    kind,
                    asset_kind,
                    &raw,
                    replicasets.as_ref(),
                ) {
                    found.push(w);
                }
            }
        }
        Ok(found)
    }
}

/// `aggregate`, for what this scan reads of it: (each caller's ARN and the models it was
/// allowed to call, in ARN order; events read; refused calls).
fn aggregate(calls: &[ModelCall]) -> (BTreeMap<String, BTreeSet<String>>, usize, usize) {
    let mut callers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut denied = 0;
    for call in calls {
        if call.refused() {
            denied += 1;
            continue;
        }
        let person = call.caller_arn.contains(SSO_ROLE_PATH) || call.caller_type == "Root" || call.caller_arn.ends_with(":root");
        if person {
            continue;
        }
        let models = callers.entry(call.caller_arn.clone()).or_default();
        if let Some(model) = call.model_id.as_ref().filter(|m| !m.is_empty()) {
            models.insert(model.clone());
        }
    }
    (callers, calls.len(), denied)
}

/// `AwsContainersConnector.scan`.
async fn scan(
    scan: &Scan,
    publisher: &mut Publisher<'_>,
    denied: &mut Vec<(String, &'static str)>,
    stop: Option<deckard_core::registry::StopCheck<'_>>,
) -> Result<(), ScanError> {
    let settings = settings_from(&scan.source_fields)?;
    let config = aws_credentials::sdk_config(
        &scan.credentials,
        &scan.source_fields,
        "ECS and EKS source",
        ALLOW_DEFAULT_CREDENTIALS_ENV_VAR,
        settings.regions.first().map(String::as_str),
    )
    .await?;
    let mut bedrock = BedrockClient::new(config.clone());
    // Asked before every call, so a stop never waits on another listing.
    let should_stop = move || stop.is_some_and(|s| s());
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;

    let identity = bedrock.identity(&settings.regions[0]).await?;
    let end = Utc::now();
    let start = end
        - if scan.lookback_hours > 0 {
            Duration::hours(scan.lookback_hours)
        } else {
            Duration::days(DEFAULT_CLOUDTRAIL_LOOKBACK_DAYS)
        };
    log::info!(
        "ECS and EKS scan starting in account {}, region(s) {}, catalog {}, using {}; reporting {}. Every workload \
         is listed as it is now. CloudTrail model callers: {}.",
        identity.account,
        settings.regions.join(", "),
        matcher.catalog_sha(),
        aws_credentials::describe(&scan.credentials),
        if settings.report_all_workloads {
            "every workload"
        } else {
            "workloads whose image is in the catalog or whose role calls AI"
        },
        if settings.read_cloudtrail {
            format!("read from {} to {}", isoformat_utc(start), isoformat_utc(end))
        } else {
            "off".into()
        }
    );

    let client = Client::new(config, &should_stop);
    let mut reading = Reading {
        client: &client,
        account: identity.account.clone(),
        identity_region: settings.regions[0].clone(),
        denied,
        listed: 0,
        first_refusal: None,
        counts: HashMap::new(),
        task_definitions: BTreeMap::new(),
        should_stop: &should_stop,
    };
    let mut found: Vec<Workload> = Vec::new();
    let mut ai_roles = HashMap::new();
    let listing: Result<(), Stop> = async {
        if settings.read_cloudtrail {
            ai_roles = reading.ai_roles(&mut bedrock, &settings.regions, start, end).await?;
        }
        for region in &settings.regions {
            let ecs = reading.ecs(region).await?;
            found.extend(ecs);
            let eks = reading.eks(region).await?;
            found.extend(eks);
        }
        Ok(())
    }
    .await;
    let stopped = match listing {
        Ok(()) => false,
        Err(Stop::Requested) => {
            // Recorded on the outcome as a cancelled scan.
            publisher.should_stop();
            log::info!("ECS and EKS scan stopped early on request after {} workload(s)", found.len());
            true
        }
        Err(Stop::Failed(e)) => return Err(e),
    };

    let sharing = workloads::role_sharing(&found);
    let selected = workloads::select_workloads(&found, &matcher, &ai_roles, settings.report_all_workloads);
    let records: Vec<Record> = selected.iter().filter_map(|s| record_for(s, &sharing)).collect();
    log_summary(&found, &selected, records.len(), &reading);
    let (listed, first_refusal) = (reading.listed, reading.first_refusal.clone());
    drop(reading);

    for chunk in records.chunks(BATCH_SIZE) {
        publisher.publish(chunk.to_vec())?;
    }
    if !stopped && !denied.is_empty() && listed == 0 {
        let scopes: Vec<&str> = denied.iter().map(|(s, _)| s.as_str()).collect();
        return Err(AwsError {
            message: format!(
                "ECS and EKS scan was refused every workload listing it tried ({}). The first: {}",
                scopes.join(", "),
                first_refusal.as_deref().unwrap_or("None")
            ),
            status: denied.iter().all(|(_, r)| *r == DENIED_PERMISSION).then_some(403),
            code: None,
        }
        .into());
    }
    Ok(())
}

/// `record_for`: one reported workload's record, or None when it has no time.
fn record_for(selected: &Selected<'_>, sharing: &HashMap<String, usize>) -> Option<Record> {
    let workload = selected.workload;
    let Some(last_seen) = workload.last_seen else {
        log::warn!(
            "{}: no create, update or start time; skipped, because last_seen is required and inventing one would date \
             the record to the scan",
            workload.external_id
        );
        return None;
    };
    let classification = selected.findings.iter().map(|f| f.classification.as_str()).find(|c| !c.is_empty());
    let install_path = workloads::pinned_images(workload).join(", ");
    let mut observations = serde_json::Map::new();
    if let Some(c) = classification {
        observations.insert("classification".into(), json!(c));
    }
    observations.insert("host_group".into(), json!(workload.cluster));
    if !install_path.is_empty() {
        observations.insert("install_path".into(), json!(install_path));
    }
    observations.insert("occurrences".into(), json!([]));
    observations.insert("permissions".into(), json!([]));
    observations.insert("service_names".into(), json!([]));
    let mut record = json!({
        "external_id": workload.external_id,
        "name": display_name(selected, sharing),
        "last_seen": pydantic_datetime(last_seen),
        "runs_on": "aws",
        "creation_source": {
            "vendor": VENDOR,
            "address": {
                "instance": workload.account,
                "scope": workload.region,
                "resource_kind": workload.kind,
                "resource_id": workload.resource_id,
            },
            "observations": observations,
            "type": "CLOUD",
        },
    });
    if !selected.models.is_empty() {
        record["llm_models"] = selected.models.iter().map(|m| json!({"name": m})).collect();
    }
    Some(Record::Agent(record))
}

/// `display_name`.
fn display_name(selected: &Selected<'_>, sharing: &HashMap<String, usize>) -> String {
    let workload = selected.workload;
    let mut name = workload.name.clone();
    if !selected.findings.is_empty() {
        let names: Vec<&str> = selected.findings.iter().map(|f| f.name.as_str()).collect();
        name.push_str(&format!(" [{}]", names.join(", ")));
    }
    let labels: Vec<String> = workload
        .roles
        .iter()
        .map(|role| {
            let last = role.rsplit('/').next().unwrap_or_default();
            let mut label = if last.is_empty() { role.clone() } else { last.to_string() };
            if workload.node_roles.contains(role) {
                label.push_str(", node role");
            }
            let shared = sharing.get(&workloads::role_key(role)).copied().unwrap_or(1);
            if shared > 1 {
                label.push_str(&format!(", shared by {shared} workloads"));
            }
            label
        })
        .collect();
    if !labels.is_empty() {
        name.push_str(&format!(" (runs as {})", labels.join("; ")));
    }
    name
}

/// `_log_summary`.
fn log_summary(found: &[Workload], selected: &[Selected<'_>], records: usize, reading: &Reading<'_, '_>) {
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for w in found {
        *by_kind.entry(w.kind).or_default() += 1;
    }
    let mut by_reason: BTreeMap<&str, usize> = BTreeMap::new();
    for s in selected {
        for r in &s.reasons {
            *by_reason.entry(r).or_default() += 1;
        }
    }
    let join = |m: &BTreeMap<&str, usize>| {
        if m.is_empty() { "none".to_string() } else { m.iter().map(|(k, n)| format!("{k}: {n}")).collect::<Vec<_>>().join(", ") }
    };
    let count = |k: &str| reading.counts.get(k).copied().unwrap_or(0);
    log::info!(
        "ECS and EKS scan listed {} workload(s) ({}); {records} reported ({}); {} AI-calling role(s) from {} model call \
         event(s), {} of them refused; {} part(s) refused",
        found.len(),
        join(&by_kind),
        join(&by_reason),
        count("ai_roles"),
        count("model_call_events"),
        count("refused_model_calls"),
        reading.denied.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_take_python_truthy_words_only() {
        let fields = |v: &str| BTreeMap::from([(REGIONS_FIELD.to_string(), "us-east-1".to_string()), (REPORT_ALL_FIELD.to_string(), v.to_string())]);
        assert!(settings_from(&fields(" Yes ")).unwrap().report_all_workloads);
        assert!(!settings_from(&fields("")).unwrap().report_all_workloads);
        assert_eq!(
            settings_from(&fields("maybe")).err().unwrap().to_string(),
            "DiscoveryConfigurationError: ECS and EKS source's 'report_all_workloads' must be true or false."
        );
    }
}
