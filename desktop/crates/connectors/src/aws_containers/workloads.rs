//! Container workloads on AWS, read off the API objects and selected. Port of
//! `discovery/cloud/aws_containers/workloads.py`; its module docstring is the spec.
//!
//! Pure: no call is made here. ECS objects arrive as the structs `client` makes of the
//! SDK's answers; Kubernetes objects as the JSON the API answered, read as the Python
//! reads its dicts (`kube`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, FixedOffset};
use deckard_classify::{Finding, Matcher, Row};
use serde_json::Value;

use crate::kube::{self, dedupe, first_max, get, list, text};

pub const ECS_SERVICE: &str = "ecs_service";
pub const ECS_TASK_GROUP: &str = "ecs_task_group";
pub const EKS_WORKLOAD: &str = "eks_workload";

const SYSTEM_NAMESPACES: &[&str] = &["kube-system", "kube-public", "kube-node-lease", "aws-observability"];
const SYSTEM_NAMESPACE_PREFIXES: &[&str] = &["amazon-"];
const IRSA_ANNOTATION: &str = "eks.amazonaws.com/role-arn";
const SERVICE_GROUP_PREFIX: &str = "service:";

pub const REASON_CATALOG: &str = "catalog";
pub const REASON_AI_ROLE: &str = "ai_role";
pub const REASON_REPORT_ALL: &str = "report_all";

pub type Time = DateTime<FixedOffset>;

#[derive(Debug, Clone)]
pub struct Workload {
    pub account: String,
    pub region: String,
    pub kind: &'static str,
    pub resource_id: String,
    pub external_id: String,
    pub name: String,
    pub images: Vec<String>,
    pub roles: Vec<String>,
    pub last_seen: Option<Time>,
    pub cluster: String,
    /// Image as declared -> the digests its running tasks or pods report, in the order
    /// first seen.
    pub digests: Vec<(String, Vec<String>)>,
    pub node_roles: Vec<String>,
}

pub struct Selected<'a> {
    pub workload: &'a Workload,
    pub findings: Vec<Finding>,
    pub reasons: Vec<&'static str>,
    pub models: Vec<String>,
}

// --- ECS --------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Deployment {
    pub task_definition: String,
    pub created_at: Option<Time>,
    pub updated_at: Option<Time>,
}

#[derive(Debug, Clone, Default)]
pub struct Service {
    pub name: String,
    pub arn: String,
    pub status: String,
    pub task_definition: String,
    pub deployments: Vec<Deployment>,
    pub created_at: Option<Time>,
}

#[derive(Debug, Clone, Default)]
pub struct Container {
    pub image: String,
    pub digest: String,
}

#[derive(Debug, Clone, Default)]
pub struct Task {
    pub group: String,
    pub task_definition_arn: String,
    pub container_instance_arn: String,
    pub override_role: String,
    pub containers: Vec<Container>,
    pub stopped_at: Option<Time>,
    pub started_at: Option<Time>,
    pub created_at: Option<Time>,
}

/// DescribeTaskDefinition's `taskDefinition`; all empty when AWS sent none.
#[derive(Debug, Clone, Default)]
pub struct TaskDefinition {
    pub arn: String,
    pub images: Vec<String>,
    pub task_role_arn: String,
}

/// `task_digests`.
fn task_digests<'a>(tasks: impl IntoIterator<Item = &'a Task>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for task in tasks {
        for c in &task.containers {
            if c.image.is_empty() || c.digest.is_empty() {
                continue;
            }
            match out.iter_mut().find(|(image, _)| *image == c.image) {
                Some((_, found)) if !found.contains(&c.digest) => found.push(c.digest.clone()),
                Some(_) => {}
                None => out.push((c.image.clone(), vec![c.digest.clone()])),
            }
        }
    }
    out
}

/// `ecs_service_workload`: one ECS service, or None when it has no name.
pub fn ecs_service_workload(
    account: &str,
    region: &str,
    cluster: &str,
    service: &Service,
    definitions: &BTreeMap<String, TaskDefinition>,
    tasks: &[&Task],
    instance_roles: &[String],
) -> Option<Workload> {
    let name = &service.name;
    if name.is_empty() {
        return None;
    }
    let mut arns: Vec<&str> =
        service.deployments.iter().map(|d| d.task_definition.as_str()).filter(|a| !a.is_empty()).collect();
    if arns.is_empty() && !service.task_definition.is_empty() {
        arns.push(&service.task_definition);
    }
    let defs: Vec<&TaskDefinition> = dedupe(arns).into_iter().filter_map(|a| definitions.get(a)).collect();
    let images = dedupe(defs.iter().flat_map(|d| d.images.iter().cloned()));
    let roles: Vec<String> =
        defs.iter().filter(|d| !d.task_role_arn.is_empty()).map(|d| role_arn(account, &d.task_role_arn)).collect();
    let node_roles: Vec<String> =
        if defs.iter().any(|d| d.task_role_arn.is_empty()) { instance_roles.to_vec() } else { Vec::new() };
    let mut times = vec![service.created_at];
    for d in &service.deployments {
        times.push(d.updated_at);
        times.push(d.created_at);
    }
    Some(Workload {
        account: account.into(),
        region: region.into(),
        kind: ECS_SERVICE,
        resource_id: format!("{cluster}/{name}"),
        external_id: service_external_id(account, region, cluster, name, &service.arn),
        name: format!("{cluster}/{name}"),
        images,
        roles: dedupe(roles.into_iter().chain(node_roles.iter().cloned())),
        last_seen: first_max(times.into_iter().flatten()),
        cluster: cluster.into(),
        digests: task_digests(tasks.iter().copied()),
        node_roles,
    })
}

/// `ecs_task_group_workload`: the tasks no service owns that share one group.
pub fn ecs_task_group_workload(
    account: &str,
    region: &str,
    cluster: &str,
    group: &str,
    tasks: &[&Task],
    definitions: &BTreeMap<String, TaskDefinition>,
    instance_roles: &[String],
) -> Workload {
    let defs: Vec<&TaskDefinition> = dedupe(tasks.iter().map(|t| t.task_definition_arn.as_str()))
        .into_iter()
        .filter_map(|a| definitions.get(a))
        .collect();
    let images = dedupe(defs.iter().flat_map(|d| d.images.iter().cloned()));
    let by_arn: HashMap<&str, &TaskDefinition> = defs.iter().map(|d| (d.arn.as_str(), *d)).collect();
    let mut roles = Vec::new();
    let mut without_role = false;
    for task in tasks {
        let role = if !task.override_role.is_empty() {
            task.override_role.clone()
        } else {
            by_arn.get(task.task_definition_arn.as_str()).map(|d| d.task_role_arn.clone()).unwrap_or_default()
        };
        if role.is_empty() {
            without_role = true;
        } else {
            roles.push(role_arn(account, &role));
        }
    }
    let node_roles: Vec<String> = if without_role { instance_roles.to_vec() } else { Vec::new() };
    let times = tasks.iter().flat_map(|t| [t.stopped_at, t.started_at, t.created_at]);
    Workload {
        account: account.into(),
        region: region.into(),
        kind: ECS_TASK_GROUP,
        resource_id: format!("{cluster}/{group}"),
        external_id: format!("{account}/{region}/{ECS_TASK_GROUP}/{cluster}/{group}"),
        name: format!("{cluster}/{group}"),
        images,
        roles: dedupe(roles.into_iter().chain(node_roles.iter().cloned())),
        last_seen: first_max(times.flatten()),
        cluster: cluster.into(),
        digests: task_digests(tasks.iter().copied()),
        node_roles,
    }
}

/// `_service_external_id`.
fn service_external_id(account: &str, region: &str, cluster: &str, name: &str, arn: &str) -> String {
    if arn.ends_with(&format!(":service/{cluster}/{name}")) {
        arn.to_string()
    } else {
        format!("{account}/{region}/{ECS_SERVICE}/{cluster}/{name}")
    }
}

/// `service_name_of`.
pub fn service_name_of(task: &Task) -> Option<&str> {
    task.group.strip_prefix(SERVICE_GROUP_PREFIX)
}

/// `task_group_of`.
pub fn task_group_of(task: &Task) -> String {
    if !task.group.is_empty() {
        return task.group.clone();
    }
    let last = task.task_definition_arn.rsplit('/').next().unwrap_or_default();
    let family = last.split(':').next().unwrap_or_default();
    if family.is_empty() { "family:unknown".into() } else { format!("family:{family}") }
}

// --- EKS --------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ClusterIdentity {
    pub irsa: HashMap<(String, String), String>,
    pub pod_identity: HashMap<(String, String), String>,
    pub node_roles: Vec<String>,
    /// (namespace pattern, labels) of each Fargate profile selector.
    pub fargate_selectors: Vec<(String, Vec<(String, String)>)>,
}

impl ClusterIdentity {
    /// `on_fargate`.
    fn on_fargate(&self, namespace: &str, labels: &HashMap<String, String>) -> bool {
        self.fargate_selectors.iter().any(|(pattern, wanted)| {
            kube::fnmatch(namespace, pattern)
                && wanted.iter().all(|(k, v)| labels.get(k).is_some_and(|have| kube::fnmatch(have, v)))
        })
    }
}

/// `irsa_annotations`.
pub fn irsa_annotations(service_accounts: &[Value]) -> HashMap<(String, String), String> {
    let mut out = HashMap::new();
    for raw in service_accounts {
        let meta = get(raw, "metadata").unwrap_or(&Value::Null);
        let value = get(meta, "annotations").and_then(|a| get(a, IRSA_ANNOTATION));
        if let Some(value) = value
            && get(meta, "namespace").is_some()
            && get(meta, "name").is_some()
        {
            out.insert((text(meta, "namespace"), text(meta, "name")), deckard_core::py::strip(&deckard_classify::document::py_str(value)).to_string());
        }
    }
    out
}

/// `_pod_labels`.
fn pod_labels(raw: &Value, path_kind: &str) -> HashMap<String, String> {
    let meta = if path_kind == "pod" {
        get(raw, "metadata")
    } else {
        let mut spec = get(raw, "spec").unwrap_or(&Value::Null);
        if path_kind == "cronjob" {
            spec = get(spec, "jobTemplate").and_then(|j| get(j, "spec")).unwrap_or(&Value::Null);
        }
        get(spec, "template").and_then(|t| get(t, "metadata"))
    };
    let labels = meta.and_then(|m| get(m, "labels")).and_then(Value::as_object);
    labels.into_iter().flatten().map(|(k, v)| (k.clone(), deckard_classify::document::py_str(v))).collect()
}

/// `_pod_digests`: a bare pod's running images' digests.
fn pod_digests(raw: &Value, path_kind: &str) -> Vec<(String, Vec<String>)> {
    if path_kind != "pod" {
        return Vec::new();
    }
    let status = get(raw, "status").unwrap_or(&Value::Null);
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for c in list(status, "initContainerStatuses").iter().chain(list(status, "containerStatuses")) {
        let image = text(c, "image");
        let image_id = text(c, "imageID");
        if image.is_empty() || !image_id.contains("@sha256:") {
            continue;
        }
        let digest = vec![format!("sha256:{}", image_id.rsplit("@sha256:").next().unwrap_or_default())];
        match out.iter_mut().find(|(i, _)| *i == image) {
            Some(entry) => entry.1 = digest,
            None => out.push((image, digest)),
        }
    }
    out
}

/// `eks_workload`: one Kubernetes object as a workload, or None when it is not its own.
#[allow(clippy::too_many_arguments)]
pub fn eks_workload(
    account: &str,
    region: &str,
    cluster: &Value,
    identity: &ClusterIdentity,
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
    let cluster_arn = Some(text(cluster, "arn"))
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| format!("arn:aws:eks:{region}:{account}:cluster/{cluster_name}"));
    let pod = kube::pod_spec(raw, path_kind);
    let images = kube::pod_images(pod);
    let ksa = Some(text(pod, "serviceAccountName")).filter(|s| !s.is_empty()).unwrap_or_else(|| "default".into());
    let key = (namespace.clone(), ksa);
    let own = identity
        .irsa
        .get(&key)
        .filter(|r| !r.is_empty())
        .or_else(|| identity.pod_identity.get(&key).filter(|r| !r.is_empty()))
        .cloned();
    let on_fargate = identity.on_fargate(&namespace, &pod_labels(raw, path_kind));
    let node_roles = if on_fargate { Vec::new() } else { identity.node_roles.clone() };
    let roles = match &own {
        Some(role) => vec![role.clone()],
        None => node_roles.clone(),
    };
    Some(Workload {
        account: account.into(),
        region: region.into(),
        kind: EKS_WORKLOAD,
        resource_id: format!("{cluster_name}/{namespace}/{path_kind}/{name}"),
        external_id: format!("{cluster_arn}/k8s/namespaces/{namespace}/{asset_kind}/{name}"),
        name: format!("{cluster_name}/{namespace}/{name}"),
        images,
        roles,
        last_seen: kube::last_seen(raw),
        cluster: cluster_name,
        digests: pod_digests(raw, path_kind),
        node_roles: if own.is_some() { Vec::new() } else { node_roles },
    })
}

// --- selection --------------------------------------------------------------------------

/// `role_arn`.
pub fn role_arn(account: &str, role: &str) -> String {
    let role = deckard_core::py::strip(role);
    if role.starts_with("arn:") { role.to_string() } else { format!("arn:aws:iam::{account}:role/{role}") }
}

/// `role_key`: `<account>/<role name>`, lowercased.
pub fn role_key(arn: &str) -> String {
    let parts: Vec<&str> = arn.split(':').collect();
    if parts.len() >= 6 && parts[2] == "iam" {
        return format!("{}/{}", parts[4], parts[5].rsplit('/').next().unwrap_or_default()).to_lowercase();
    }
    arn.rsplit('/').next().unwrap_or_default().to_lowercase()
}

/// `match_images`: the catalog agents whose `images` name one of these references.
pub fn match_images(matcher: &Matcher, images: &[String]) -> Vec<Finding> {
    if images.is_empty() {
        return Vec::new();
    }
    let rows: Vec<Row> = images
        .iter()
        .map(|image| Row {
            kind: "container".into(),
            id: image.split('@').next().unwrap_or_default().to_string(),
            ..Default::default()
        })
        .collect();
    matcher.match_rows(&rows).findings
}

/// `select_workloads`.
pub fn select_workloads<'a>(
    workloads: &'a [Workload],
    matcher: &Matcher,
    ai_roles: &HashMap<String, BTreeSet<String>>,
    report_all: bool,
) -> Vec<Selected<'a>> {
    let mut selected = Vec::new();
    for workload in workloads {
        let findings = match_images(matcher, &workload.images);
        let matched: Vec<&String> = workload.roles.iter().filter(|r| ai_roles.contains_key(&role_key(r))).collect();
        let mut reasons = Vec::new();
        if !findings.is_empty() {
            reasons.push(REASON_CATALOG);
        }
        if !matched.is_empty() {
            reasons.push(REASON_AI_ROLE);
        }
        if report_all && reasons.is_empty() {
            reasons.push(REASON_REPORT_ALL);
        }
        if !reasons.is_empty() {
            let models: BTreeSet<String> = matched.iter().flat_map(|r| ai_roles[&role_key(r)].iter().cloned()).collect();
            selected.push(Selected { workload, findings, reasons, models: models.into_iter().collect() });
        }
    }
    selected
}

/// `role_sharing`.
pub fn role_sharing(workloads: &[Workload]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for workload in workloads {
        let keys: BTreeSet<String> = workload.roles.iter().map(|r| role_key(r)).collect();
        for key in keys {
            *counts.entry(key).or_default() += 1;
        }
    }
    counts
}

/// `pinned_images`.
pub fn pinned_images(workload: &Workload) -> Vec<String> {
    let mut out = Vec::new();
    for image in &workload.images {
        let digests = workload.digests.iter().find(|(i, _)| i == image).map(|(_, d)| d.as_slice()).unwrap_or(&[]);
        if image.contains('@') || digests.is_empty() {
            out.push(image.clone());
        } else {
            out.extend(digests.iter().map(|d| format!("{image}@{d}")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_keys_join_two_spellings_of_one_role() {
        assert_eq!(role_key("arn:aws:iam::1:role/service-role/Agent-Task-Role"), "1/agent-task-role");
        assert_eq!(role_key("arn:aws:iam::1:role/agent-task-role"), "1/agent-task-role");
        assert_eq!(role_key("Bare-Role"), "bare-role");
        assert_eq!(role_arn("1", " bare "), "arn:aws:iam::1:role/bare");
    }

    #[test]
    fn a_serviceless_task_stands_for_its_group_or_family() {
        let task = |group: &str, arn: &str| Task { group: group.into(), task_definition_arn: arn.into(), ..Default::default() };
        assert_eq!(task_group_of(&task("batch", "")), "batch");
        assert_eq!(task_group_of(&task("", "arn:aws:ecs:r:1:task-definition/nightly:3")), "family:nightly");
        assert_eq!(task_group_of(&task("", "")), "family:unknown");
        assert_eq!(service_name_of(&task("service:web", "")), Some("web"));
    }
}
