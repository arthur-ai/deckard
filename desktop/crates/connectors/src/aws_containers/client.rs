//! Reading ECS, EKS, EC2 and IAM, and minting EKS's Kubernetes token. Port of
//! `discovery/cloud/aws_containers/client.py`; its docstring is the spec.
//!
//! The AWS calls go through the AWS SDK for Rust, one client per service and region;
//! what each answers is turned into the few fields `workloads` reads. The Kubernetes
//! calls are `kube`'s.

use std::time::{Duration, SystemTime};

use aws_config::{Region, SdkConfig};
use aws_credential_types::provider::ProvideCredentials;
use aws_sigv4::{
    http_request::{SignableBody, SignableRequest, SignatureLocation, SigningSettings, sign},
    sign::v4,
};
use aws_smithy_runtime_api::client::{identity::Identity, result::SdkError};
use aws_smithy_types::{DateTime as SmithyTime, error::metadata::ProvideErrorMetadata};
use base64::Engine;
use chrono::{TimeZone, Utc};
use deckard_core::scan::ScanError;
use serde_json::{Value, json};

use super::workloads::{Container, Deployment, Service, Task, TaskDefinition, Time};
use crate::kube::{KubeError, dedupe};

pub const PAGE_SIZE: i32 = 100;
const MAX_PAGES: usize = 1000;
const DESCRIBE_SERVICES_BATCH: usize = 10;
const DESCRIBE_TASKS_BATCH: usize = 100;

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
const DENIED_CODES: &[&str] = &["AccessDenied", "AccessDeniedException", "OptInRequired", "UnauthorizedOperation"];

/// `AwsContainersError`.
#[derive(Debug, Clone)]
pub struct AwsError {
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<String>,
}

impl From<AwsError> for ScanError {
    fn from(e: AwsError) -> Self {
        ScanError::Vendor { kind: "AwsContainersError", message: e.message, status: e.status, code: e.code }
    }
}

/// Why a call returned nothing: AWS's refusal, or the scan's stop check (`ScanStopped`).
pub enum Fail {
    Aws(AwsError),
    Stopped,
}

impl From<AwsError> for Fail {
    fn from(e: AwsError) -> Self {
        Fail::Aws(e)
    }
}

/// `_aws_error`.
fn error<E, R>(service: &str, operation: &str, region: &str, e: SdkError<E, R>) -> AwsError
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: std::fmt::Debug,
{
    match &e {
        SdkError::ServiceError(context) => {
            let err = context.err();
            let code = err.code().unwrap_or_default().to_string();
            let message: String = deckard_core::py::strip(err.message().unwrap_or_default()).chars().take(300).collect();
            let status = if REFUSED_CODES.contains(&code.as_str()) {
                Some(401)
            } else if DENIED_CODES.contains(&code.as_str()) {
                Some(403)
            } else {
                None
            };
            let label = if operation == "AssumeRole" { "STS" } else { service };
            AwsError {
                message: format!(
                    "{label} {operation} in {region} failed: {code}{}",
                    if message.is_empty() { String::new() } else { format!(": {message}") }
                ),
                status,
                code: (!code.is_empty()).then_some(code),
            }
        }
        _ => AwsError {
            message: format!(
                "{service} in {region} could not be reached: {}",
                aws_smithy_types::error::display::DisplayErrorContext(&e)
            ),
            status: None,
            code: None,
        },
    }
}

/// The SDK's timestamp, at microseconds as botocore's.
fn time(t: Option<&SmithyTime>) -> Option<Time> {
    let t = t?;
    Utc.timestamp_opt(t.secs(), t.subsec_nanos() / 1000 * 1000).single().map(|t| t.fixed_offset())
}

fn text(s: Option<&str>) -> String {
    s.unwrap_or_default().to_string()
}

/// One scan's AWS reads, one call at a time, each preceded by the stop check.
pub struct Client<'s> {
    config: SdkConfig,
    should_stop: &'s dyn Fn() -> bool,
}

/// `_pages`: every item of a list call, following `nextToken`.
async fn pages<F, Fut>(mut fetch: F, describe: impl Fn() -> String) -> Result<Vec<String>, Fail>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<String>, Option<String>), Fail>>,
{
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let (items, next) = fetch(token.clone()).await?;
        out.extend(items);
        if next.as_deref().is_none_or(str::is_empty) || next == token {
            return Ok(out);
        }
        token = next;
    }
    log::warn!("{} still had pages after {MAX_PAGES}; the listing is incomplete", describe());
    Ok(out)
}

impl<'s> Client<'s> {
    pub fn new(config: SdkConfig, should_stop: &'s dyn Fn() -> bool) -> Self {
        Self { config, should_stop }
    }

    fn check(&self) -> Result<(), Fail> {
        if (self.should_stop)() { Err(Fail::Stopped) } else { Ok(()) }
    }

    fn ecs(&self, region: &str) -> aws_sdk_ecs::Client {
        let conf = aws_sdk_ecs::config::Builder::from(&self.config).region(Region::new(region.to_string())).build();
        aws_sdk_ecs::Client::from_conf(conf)
    }

    fn eks(&self, region: &str) -> aws_sdk_eks::Client {
        let conf = aws_sdk_eks::config::Builder::from(&self.config).region(Region::new(region.to_string())).build();
        aws_sdk_eks::Client::from_conf(conf)
    }

    // --- ECS ------------------------------------------------------------------------

    /// Every ECS cluster's ARN in the region.
    pub async fn ecs_clusters(&self, region: &str) -> Result<Vec<String>, Fail> {
        let client = self.ecs(region);
        pages(
            |token| {
                let client = client.clone();
                async move {
                    self.check()?;
                    let page = client
                        .list_clusters()
                        .max_results(PAGE_SIZE)
                        .set_next_token(token)
                        .send()
                        .await
                        .map_err(|e| error("ecs", "ListClusters", region, e))?;
                    Ok((page.cluster_arns().to_vec(), page.next_token().map(str::to_string)))
                }
            },
            || format!("ecs ListClusters in {region}"),
        )
        .await
    }

    /// Every service in the cluster, described.
    pub async fn ecs_services(&self, region: &str, cluster: &str) -> Result<Vec<Service>, Fail> {
        let client = self.ecs(region);
        let arns = pages(
            |token| {
                let client = client.clone();
                async move {
                    self.check()?;
                    let page = client
                        .list_services()
                        .cluster(cluster)
                        .max_results(PAGE_SIZE)
                        .set_next_token(token)
                        .send()
                        .await
                        .map_err(|e| error("ecs", "ListServices", region, e))?;
                    Ok((page.service_arns().to_vec(), page.next_token().map(str::to_string)))
                }
            },
            || format!("ecs ListServices in {region}"),
        )
        .await?;
        let mut out = Vec::new();
        for batch in arns.chunks(DESCRIBE_SERVICES_BATCH) {
            self.check()?;
            let body = client
                .describe_services()
                .cluster(cluster)
                .set_services(Some(batch.to_vec()))
                .send()
                .await
                .map_err(|e| error("ecs", "DescribeServices", region, e))?;
            for s in body.services() {
                out.push(Service {
                    name: text(s.service_name()),
                    arn: text(s.service_arn()),
                    status: text(s.status()),
                    task_definition: text(s.task_definition()),
                    deployments: s
                        .deployments()
                        .iter()
                        .map(|d| Deployment {
                            task_definition: text(d.task_definition()),
                            created_at: time(d.created_at()),
                            updated_at: time(d.updated_at()),
                        })
                        .collect(),
                    created_at: time(s.created_at()),
                });
            }
        }
        Ok(out)
    }

    /// Every running task in the cluster, and those stopped recently, described.
    pub async fn ecs_tasks(&self, region: &str, cluster: &str) -> Result<Vec<Task>, Fail> {
        let client = self.ecs(region);
        let mut arns = Vec::new();
        for status in [aws_sdk_ecs::types::DesiredStatus::Running, aws_sdk_ecs::types::DesiredStatus::Stopped] {
            arns.extend(
                pages(
                    |token| {
                        let (client, status) = (client.clone(), status.clone());
                        async move {
                            self.check()?;
                            let page = client
                                .list_tasks()
                                .cluster(cluster)
                                .desired_status(status)
                                .max_results(PAGE_SIZE)
                                .set_next_token(token)
                                .send()
                                .await
                                .map_err(|e| error("ecs", "ListTasks", region, e))?;
                            Ok((page.task_arns().to_vec(), page.next_token().map(str::to_string)))
                        }
                    },
                    || format!("ecs ListTasks in {region}"),
                )
                .await?,
            );
        }
        let mut out = Vec::new();
        for batch in dedupe(arns).chunks(DESCRIBE_TASKS_BATCH) {
            self.check()?;
            let body = client
                .describe_tasks()
                .cluster(cluster)
                .set_tasks(Some(batch.to_vec()))
                .send()
                .await
                .map_err(|e| error("ecs", "DescribeTasks", region, e))?;
            for t in body.tasks() {
                out.push(Task {
                    group: text(t.group()),
                    task_definition_arn: text(t.task_definition_arn()),
                    container_instance_arn: text(t.container_instance_arn()),
                    override_role: text(t.overrides().and_then(|o| o.task_role_arn())),
                    containers: t
                        .containers()
                        .iter()
                        .map(|c| Container { image: text(c.image()), digest: text(c.image_digest()) })
                        .collect(),
                    stopped_at: time(t.stopped_at()),
                    started_at: time(t.started_at()),
                    created_at: time(t.created_at()),
                });
            }
        }
        Ok(out)
    }

    /// One task definition revision.
    pub async fn task_definition(&self, region: &str, arn: &str) -> Result<TaskDefinition, Fail> {
        self.check()?;
        let body = self
            .ecs(region)
            .describe_task_definition()
            .task_definition(arn)
            .send()
            .await
            .map_err(|e| error("ecs", "DescribeTaskDefinition", region, e))?;
        Ok(body
            .task_definition()
            .map(|d| TaskDefinition {
                arn: text(d.task_definition_arn()),
                images: d.container_definitions().iter().filter_map(|c| c.image()).filter(|i| !i.is_empty()).map(str::to_string).collect(),
                task_role_arn: text(d.task_role_arn()),
            })
            .unwrap_or_default())
    }

    /// The IAM roles the EC2 instances behind these container instances run as.
    pub async fn container_instance_roles(&self, region: &str, cluster: &str, instances: &[String]) -> Result<Vec<String>, Fail> {
        let ecs = self.ecs(region);
        let mut instance_ids = Vec::new();
        for batch in dedupe(instances.iter().cloned()).chunks(PAGE_SIZE as usize) {
            self.check()?;
            let body = ecs
                .describe_container_instances()
                .cluster(cluster)
                .set_container_instances(Some(batch.to_vec()))
                .send()
                .await
                .map_err(|e| error("ecs", "DescribeContainerInstances", region, e))?;
            instance_ids.extend(
                body.container_instances().iter().filter_map(|ci| ci.ec2_instance_id()).filter(|i| !i.is_empty()).map(str::to_string),
            );
        }
        let ec2 = aws_sdk_ec2::Client::from_conf(
            aws_sdk_ec2::config::Builder::from(&self.config).region(Region::new(region.to_string())).build(),
        );
        let mut profiles = Vec::new();
        for batch in dedupe(instance_ids).chunks(PAGE_SIZE as usize) {
            self.check()?;
            let body = ec2
                .describe_instances()
                .set_instance_ids(Some(batch.to_vec()))
                .send()
                .await
                .map_err(|e| error("ec2", "DescribeInstances", region, e))?;
            for reservation in body.reservations() {
                for instance in reservation.instances() {
                    let arn = text(instance.iam_instance_profile().and_then(|p| p.arn()));
                    if !arn.is_empty() {
                        profiles.push(arn.rsplit('/').next().unwrap_or_default().to_string());
                    }
                }
            }
        }
        let iam = aws_sdk_iam::Client::from_conf(
            aws_sdk_iam::config::Builder::from(&self.config).region(Region::new(region.to_string())).build(),
        );
        let mut roles = Vec::new();
        for name in dedupe(profiles) {
            self.check()?;
            let body = iam
                .get_instance_profile()
                .instance_profile_name(&name)
                .send()
                .await
                .map_err(|e| error("iam", "GetInstanceProfile", region, e))?;
            if let Some(profile) = body.instance_profile() {
                roles.extend(profile.roles().iter().map(|r| r.arn()).filter(|a| !a.is_empty()).map(str::to_string));
            }
        }
        Ok(dedupe(roles))
    }

    // --- EKS ------------------------------------------------------------------------

    /// Every EKS cluster's name in the region.
    pub async fn eks_clusters(&self, region: &str) -> Result<Vec<String>, Fail> {
        let client = self.eks(region);
        pages(
            |token| {
                let client = client.clone();
                async move {
                    self.check()?;
                    let page = client
                        .list_clusters()
                        .max_results(PAGE_SIZE)
                        .set_next_token(token)
                        .send()
                        .await
                        .map_err(|e| error("eks", "ListClusters", region, e))?;
                    Ok((page.clusters().to_vec(), page.next_token().map(str::to_string)))
                }
            },
            || format!("eks ListClusters in {region}"),
        )
        .await
    }

    /// `eks_cluster`: as the JSON botocore would hand back, for the fields read.
    pub async fn eks_cluster(&self, region: &str, name: &str) -> Result<Value, Fail> {
        self.check()?;
        let body = self
            .eks(region)
            .describe_cluster()
            .name(name)
            .send()
            .await
            .map_err(|e| error("eks", "DescribeCluster", region, e))?;
        let Some(c) = body.cluster() else { return Ok(json!({})) };
        let mut out = serde_json::Map::new();
        for (key, value) in [
            ("name", c.name()),
            ("arn", c.arn()),
            ("endpoint", c.endpoint()),
            ("status", c.status().map(|s| s.as_str())),
        ] {
            if let Some(v) = value {
                out.insert(key.into(), json!(v));
            }
        }
        if let Some(ca) = c.certificate_authority() {
            out.insert("certificateAuthority".into(), json!({"data": ca.data()}));
        }
        Ok(Value::Object(out))
    }

    async fn eks_pages(
        &self,
        region: &str,
        operation: &'static str,
        fetch: impl AsyncFn(Option<String>) -> Result<(Vec<String>, Option<String>), Fail>,
    ) -> Result<Vec<String>, Fail> {
        pages(
            |token| async {
                self.check()?;
                fetch(token).await
            },
            || format!("eks {operation} in {region}"),
        )
        .await
    }

    /// The node roles of the cluster's managed node groups.
    pub async fn node_roles(&self, region: &str, cluster: &str) -> Result<Vec<String>, Fail> {
        let client = self.eks(region);
        let groups = self
            .eks_pages(region, "ListNodegroups", async |token| {
                let page = client
                    .list_nodegroups()
                    .cluster_name(cluster)
                    .max_results(PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("eks", "ListNodegroups", region, e))?;
                Ok((page.nodegroups().to_vec(), page.next_token().map(str::to_string)))
            })
            .await?;
        let mut roles = Vec::new();
        for group in groups {
            self.check()?;
            let body = client
                .describe_nodegroup()
                .cluster_name(cluster)
                .nodegroup_name(group)
                .send()
                .await
                .map_err(|e| error("eks", "DescribeNodegroup", region, e))?;
            let role = text(body.nodegroup().and_then(|g| g.node_role()));
            if !role.is_empty() {
                roles.push(role);
            }
        }
        Ok(dedupe(roles))
    }

    /// Every Fargate profile's selectors, as (namespace pattern, labels).
    pub async fn fargate_selectors(&self, region: &str, cluster: &str) -> Result<Vec<(String, Vec<(String, String)>)>, Fail> {
        let client = self.eks(region);
        let profiles = self
            .eks_pages(region, "ListFargateProfiles", async |token| {
                let page = client
                    .list_fargate_profiles()
                    .cluster_name(cluster)
                    .max_results(PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("eks", "ListFargateProfiles", region, e))?;
                Ok((page.fargate_profile_names().to_vec(), page.next_token().map(str::to_string)))
            })
            .await?;
        let mut out = Vec::new();
        for profile in profiles {
            self.check()?;
            let body = client
                .describe_fargate_profile()
                .cluster_name(cluster)
                .fargate_profile_name(profile)
                .send()
                .await
                .map_err(|e| error("eks", "DescribeFargateProfile", region, e))?;
            for selector in body.fargate_profile().map(|p| p.selectors()).unwrap_or_default() {
                let namespace = text(selector.namespace());
                if !namespace.is_empty() {
                    let labels = selector.labels().map(|l| l.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
                    out.push((namespace, labels));
                }
            }
        }
        Ok(out)
    }

    /// (namespace, service account) -> the role its Pod Identity association binds.
    pub async fn pod_identity_roles(&self, region: &str, cluster: &str) -> Result<Vec<((String, String), String)>, Fail> {
        let client = self.eks(region);
        let ids = self
            .eks_pages(region, "ListPodIdentityAssociations", async |token| {
                let page = client
                    .list_pod_identity_associations()
                    .cluster_name(cluster)
                    .max_results(PAGE_SIZE)
                    .set_next_token(token)
                    .send()
                    .await
                    .map_err(|e| error("eks", "ListPodIdentityAssociations", region, e))?;
                let ids = page.associations().iter().map(|a| text(a.association_id())).collect();
                Ok((ids, page.next_token().map(str::to_string)))
            })
            .await?;
        let mut out: Vec<((String, String), String)> = Vec::new();
        for id in ids {
            self.check()?;
            let body = client
                .describe_pod_identity_association()
                .cluster_name(cluster)
                .association_id(id)
                .send()
                .await
                .map_err(|e| error("eks", "DescribePodIdentityAssociation", region, e))?;
            let Some(a) = body.association() else { continue };
            let (role, namespace, account) = (text(a.role_arn()), text(a.namespace()), text(a.service_account()));
            if !role.is_empty() && !namespace.is_empty() && !account.is_empty() {
                let key = (namespace, account);
                match out.iter_mut().find(|(k, _)| *k == key) {
                    Some(entry) => entry.1 = role,
                    None => out.push((key, role)),
                }
            }
        }
        Ok(out)
    }

    // --- the Kubernetes token -------------------------------------------------------

    /// The source's credentials, resolved once per cluster for its tokens.
    pub async fn identity(&self) -> Result<Identity, KubeError> {
        let provider = self
            .config
            .credentials_provider()
            .ok_or_else(|| KubeError { message: "no AWS credentials to sign the Kubernetes token with".into(), status: None })?;
        let credentials = provider
            .provide_credentials()
            .await
            .map_err(|e| KubeError { message: format!("no AWS credentials to sign the Kubernetes token with: {e}"), status: None })?;
        Ok(credentials.into())
    }

    /// `presigned_token`: EKS's bearer token, a presigned STS `GetCallerIdentity` URL
    /// signing the cluster's name in `x-k8s-aws-id`, as `aws eks get-token` mints it.
    pub fn token(&self, identity: &Identity, region: &str, cluster: &str) -> Result<String, KubeError> {
        let fail = |e: String| KubeError { message: format!("the Kubernetes token could not be signed: {e}"), status: None };
        let endpoint = std::env::var("AWS_ENDPOINT_URL_STS")
            .ok()
            .filter(|e| !e.is_empty())
            .or_else(|| self.config.endpoint_url().map(str::to_string))
            .unwrap_or_else(|| format!("https://sts.{region}.amazonaws.com"));
        let endpoint = endpoint.trim_end_matches('/');
        let url = format!("{endpoint}/?Action=GetCallerIdentity&Version=2011-06-15");
        let host = endpoint.split_once("://").map_or(endpoint, |(_, h)| h).split('/').next().unwrap_or_default();
        let mut settings = SigningSettings::default();
        settings.signature_location = SignatureLocation::QueryParams;
        settings.expires_in = Some(Duration::from_secs(60));
        let params = v4::SigningParams::builder()
            .identity(identity)
            .region(region)
            .name("sts")
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .map_err(|e| fail(e.to_string()))?
            .into();
        let request =
            SignableRequest::new("GET", &url, [("host", host), ("x-k8s-aws-id", cluster)].into_iter(), SignableBody::Bytes(&[]))
                .map_err(|e| fail(e.to_string()))?;
        let (instructions, _) = sign(request, &params).map_err(|e| fail(e.to_string()))?.into_parts();
        let mut signed = url.clone();
        for (name, value) in instructions.params() {
            signed.push_str(&format!("&{name}={}", crate::google_http::encode(value)));
        }
        Ok(format!("k8s-aws-v1.{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signed)))
    }
}
