//! Container workloads on Google Cloud, read off the API objects and selected. Port of
//! `discovery/cloud/gcp_containers/workloads.py`; its module docstring is the spec.
//! Objects arrive as the JSON Google and Kubernetes answered (`kube` reads them).

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, FixedOffset};
use deckard_classify::{Finding, Matcher, document::py_str};
use serde_json::Value;

use crate::kube::{self, dedupe, get, list, text};

pub const CLOUD_RUN_SERVICE: &str = "cloud_run_service";
pub const CLOUD_RUN_JOB: &str = "cloud_run_job";
pub const GKE_WORKLOAD: &str = "gke_workload";
const SYSTEM_NAMESPACES: &[&str] = &["kube-system", "kube-public", "kube-node-lease"];
const SYSTEM_NAMESPACE_PREFIXES: &[&str] = &["gke-", "gmp-"];
const WORKLOAD_IDENTITY_ANNOTATION: &str = "iam.gke.io/gcp-service-account";
pub const DEFAULT_SERVICE_ACCOUNT: &str = "default";

pub const REASON_CATALOG: &str = "catalog";
pub const REASON_AI_SERVICE_ACCOUNT: &str = "ai_service_account";
pub const REASON_REPORT_ALL: &str = "report_all";

#[derive(Debug, Clone)]
pub struct Workload {
    pub project: String,
    pub location: String,
    pub kind: &'static str,
    pub resource_id: String,
    pub external_id: String,
    pub name: String,
    pub images: Vec<String>,
    pub service_accounts: Vec<String>,
    pub last_seen: Option<DateTime<FixedOffset>>,
    pub cluster: Option<String>,
    pub node_service_accounts: Vec<String>,
}

pub struct Selected<'a> {
    pub workload: &'a Workload,
    pub findings: Vec<Finding>,
    pub reasons: Vec<&'static str>,
    pub matched: Vec<String>,
}

/// `cloud_run_workload`: one Cloud Run v2 Service or Job, or None when its name cannot
/// be addressed.
pub fn cloud_run_workload(project: &str, raw: &Value, kind: &'static str) -> Option<Workload> {
    let name = text(raw, "name");
    let parts: Vec<&str> = name.split('/').collect();
    let collection = if kind == CLOUD_RUN_SERVICE { "services" } else { "jobs" };
    if parts.len() != 6
        || parts[0] != "projects"
        || parts[2] != "locations"
        || parts[4] != collection
        || [parts[1], parts[3], parts[5]].iter().any(|p| deckard_core::py::strip(p).is_empty())
    {
        return None;
    }
    let mut template = get(raw, "template").unwrap_or(&Value::Null);
    if kind == CLOUD_RUN_JOB {
        template = get(template, "template").unwrap_or(&Value::Null);
    }
    let images = list(template, "containers").iter().filter(|c| get(c, "image").is_some()).map(|c| text(c, "image")).collect();
    let account = Some(text(template, "serviceAccount")).filter(|a| !a.is_empty()).unwrap_or_else(|| DEFAULT_SERVICE_ACCOUNT.into());
    Some(Workload {
        project: project.into(),
        location: parts[3].into(),
        kind,
        resource_id: parts[5].into(),
        external_id: name.clone(),
        name: parts[5].into(),
        images,
        service_accounts: vec![account],
        last_seen: kube::timestamp(raw.get("updateTime")).or_else(|| kube::timestamp(raw.get("createTime"))),
        cluster: None,
        node_service_accounts: Vec::new(),
    })
}

/// `ClusterIdentity`: what a GKE cluster says about the identity its pods call Google as.
pub struct ClusterIdentity {
    pub workload_identity: bool,
    pub node_service_accounts: Vec<String>,
}

impl ClusterIdentity {
    /// `ClusterIdentity.of`.
    pub fn of(cluster: &Value) -> Self {
        let wi = get(cluster, "workloadIdentityConfig").and_then(|c| get(c, "workloadPool")).is_some();
        let mut accounts = Vec::new();
        for pool in list(cluster, "nodePools") {
            let config = get(pool, "config").unwrap_or(&Value::Null);
            let mode = get(config, "workloadMetadataConfig").map(|c| text(c, "mode")).unwrap_or_default();
            if mode == "GCE_METADATA" || (mode != "GKE_METADATA" && !wi) {
                let account = text(config, "serviceAccount");
                accounts.push(if account.is_empty() { DEFAULT_SERVICE_ACCOUNT.to_string() } else { account });
            }
        }
        ClusterIdentity { workload_identity: wi, node_service_accounts: dedupe(accounts) }
    }
}

/// `workload_identity_annotations`: (namespace, KSA) -> the GCP service account.
pub fn workload_identity_annotations(service_accounts: &[Value]) -> HashMap<(String, String), String> {
    let mut out = HashMap::new();
    for raw in service_accounts {
        let meta = get(raw, "metadata").unwrap_or(&Value::Null);
        if let Some(value) = get(meta, "annotations").and_then(|a| get(a, WORKLOAD_IDENTITY_ANNOTATION))
            && get(meta, "namespace").is_some()
            && get(meta, "name").is_some()
        {
            out.insert((text(meta, "namespace"), text(meta, "name")), py_str(value));
        }
    }
    out
}

/// `gke_workload`: one Kubernetes object as a workload, or None when it is not its own.
#[allow(clippy::too_many_arguments)]
pub fn gke_workload(
    project: &str,
    cluster: &Value,
    identity: &ClusterIdentity,
    annotations: &HashMap<(String, String), String>,
    path_kind: &str,
    asset_kind: &str,
    raw: &Value,
    replicasets: Option<&BTreeSet<(String, String)>>,
) -> Option<Workload> {
    let meta = get(raw, "metadata").unwrap_or(&Value::Null);
    let namespace = text(meta, "namespace");
    let name = text(meta, "name");
    if namespace.is_empty() || name.is_empty() {
        return None;
    }
    if kube::folded(path_kind, &namespace, meta, replicasets) {
        return None;
    }
    if SYSTEM_NAMESPACES.contains(&namespace.as_str()) || SYSTEM_NAMESPACE_PREFIXES.iter().any(|p| namespace.starts_with(p)) {
        return None;
    }
    let cluster_name = text(cluster, "name");
    let location = text(cluster, "location");
    let pod = kube::pod_spec(raw, path_kind);
    let images = kube::pod_images(pod);
    let ksa = Some(text(pod, "serviceAccountName")).filter(|s| !s.is_empty()).unwrap_or_else(|| "default".into());
    let annotated = if identity.workload_identity {
        annotations.get(&(namespace.clone(), ksa.clone())).filter(|a| !a.is_empty()).cloned()
    } else {
        None
    };
    let node_accounts: Vec<String> =
        identity.node_service_accounts.iter().filter(|a| Some(*a) != annotated.as_ref()).cloned().collect();
    let accounts = dedupe(annotated.into_iter().chain(node_accounts.iter().cloned()));
    Some(Workload {
        project: project.into(),
        location: location.clone(),
        kind: GKE_WORKLOAD,
        resource_id: format!("{cluster_name}/{namespace}/{path_kind}/{name}"),
        external_id: format!(
            "projects/{project}/locations/{location}/clusters/{cluster_name}/k8s/namespaces/{namespace}/{asset_kind}/{name}"
        ),
        name: format!("{cluster_name}/{namespace}/{name}"),
        images,
        service_accounts: accounts,
        last_seen: kube::last_seen(raw),
        cluster: Some(cluster_name),
        node_service_accounts: node_accounts,
    })
}

/// `resolve_default_accounts`: `default` replaced by the project's email, or dropped.
pub fn resolve_default_accounts(mut workload: Workload, resolved: Option<&str>) -> Workload {
    let resolve = |accounts: &[String]| -> Vec<String> {
        dedupe(accounts.iter().flat_map(|a| {
            if a == DEFAULT_SERVICE_ACCOUNT { resolved.map(str::to_string).into_iter().collect::<Vec<_>>() } else { vec![a.clone()] }
        }))
    };
    workload.service_accounts = resolve(&workload.service_accounts);
    workload.node_service_accounts = resolve(&workload.node_service_accounts);
    workload
}

/// `select_workloads`.
pub fn select_workloads<'a>(
    workloads: &'a [Workload],
    matcher: &Matcher,
    ai_service_accounts: &BTreeSet<String>,
    report_all: bool,
) -> Vec<Selected<'a>> {
    let ai: BTreeSet<String> = ai_service_accounts.iter().map(|a| a.to_lowercase()).collect();
    let mut selected = Vec::new();
    for workload in workloads {
        let findings = crate::aws_containers::match_images(matcher, &workload.images);
        let node: BTreeSet<String> = workload.node_service_accounts.iter().map(|a| a.to_lowercase()).collect();
        let matched: Vec<String> = workload
            .service_accounts
            .iter()
            .filter(|a| ai.contains(&a.to_lowercase()) && !node.contains(&a.to_lowercase()))
            .cloned()
            .collect();
        let mut reasons = Vec::new();
        if !findings.is_empty() {
            reasons.push(REASON_CATALOG);
        }
        if !matched.is_empty() {
            reasons.push(REASON_AI_SERVICE_ACCOUNT);
        }
        if report_all && reasons.is_empty() {
            reasons.push(REASON_REPORT_ALL);
        }
        if !reasons.is_empty() {
            selected.push(Selected { workload, findings, reasons, matched });
        }
    }
    selected
}
