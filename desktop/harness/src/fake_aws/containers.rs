//! The ECS, EKS, EC2 and IAM calls the aws_containers connector makes.
//!
//! FIXTURES are named `<service>.<Operation>[.<cluster>[.<status>]]`: ECS's per-cluster
//! calls by the cluster's name (the request names it by ARN), `ListTasks` also by the
//! desired status. A describe call is answered with the items of its fixture it asked
//! for, so a fixture holds a cluster's every service or task and the batches the
//! connector makes show in the recorded line (`n=10`). A call for one thing by name
//! (`DescribeTaskDefinition`, `DescribeCluster`, `DescribeNodegroup`, ...,
//! `GetInstanceProfile`) reads its fixture's `{"by": {name: body}}`, and records the name.
//! EC2's `DescribeInstances` fixture is `{"instances": {id: instance profile ARN}}` and
//! IAM's `GetInstanceProfile` one `{"by": {name: {"roles": [role ARN, ...]}}}`; the fake
//! writes the XML.

use std::collections::HashMap;

use axum::{
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{Call, Protocol, xml};

type Identified = (String, String, usize, Protocol, String, Value);

fn page_of(token: Option<&str>) -> usize {
    token.and_then(|t| t.strip_prefix("page-")).and_then(|n| n.parse().ok()).unwrap_or(0)
}

pub fn identify(
    service: &str,
    method: &Method,
    path: &str,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Identified, String> {
    match service {
        "ecs" => {
            let target = headers.get("x-amz-target").and_then(|v| v.to_str().ok()).unwrap_or("");
            let operation = target.rsplit('.').next().unwrap_or("").to_string();
            let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let cluster = request["cluster"].as_str().map(|c| c.rsplit('/').next().unwrap_or(c).to_string());
            let page = page_of(request["nextToken"].as_str());
            let max = format!("maxResults={}", request["maxResults"]);
            let count = |key: &str| format!("n={}", request[key].as_array().map_or(0, Vec::len));
            let per_cluster = |op: &str| match &cluster {
                Some(c) => Ok(format!("ecs.{op}.{c}")),
                None => Err(format!("ECS {op} with no cluster")),
            };
            let (fixture, detail) = match operation.as_str() {
                "ListClusters" => ("ecs.ListClusters".to_string(), max),
                "ListServices" => (per_cluster("ListServices")?, max),
                "DescribeServices" => (per_cluster("DescribeServices")?, count("services")),
                "ListTasks" => (
                    format!("{}.{}", per_cluster("ListTasks")?, request["desiredStatus"].as_str().unwrap_or("-")),
                    max,
                ),
                "DescribeTasks" => (per_cluster("DescribeTasks")?, count("tasks")),
                "DescribeContainerInstances" => {
                    (per_cluster("DescribeContainerInstances")?, count("containerInstances"))
                }
                "DescribeTaskDefinition" => (
                    "ecs.DescribeTaskDefinition".to_string(),
                    request["taskDefinition"].as_str().unwrap_or_default().to_string(),
                ),
                other => return Err(format!("unknown ECS call {other}")),
            };
            Ok((operation, fixture, page, Protocol::Json11Lower, detail, request))
        }
        "eks" => {
            if method != Method::GET {
                return Err(format!("unknown EKS call {method} {path}"));
            }
            let page = page_of(query.get("nextToken").map(String::as_str));
            let max = format!("maxResults={}", query.get("maxResults").map(String::as_str).unwrap_or("-"));
            let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
            let (operation, fixture, detail) = match segments.as_slice() {
                ["clusters"] => ("ListClusters", "eks.ListClusters".to_string(), max),
                ["clusters", name] => ("DescribeCluster", "eks.DescribeCluster".to_string(), name.to_string()),
                ["clusters", name, "node-groups"] => ("ListNodegroups", format!("eks.ListNodegroups.{name}"), max),
                ["clusters", name, "node-groups", group] => {
                    ("DescribeNodegroup", format!("eks.DescribeNodegroup.{name}"), group.to_string())
                }
                ["clusters", name, "fargate-profiles"] => {
                    ("ListFargateProfiles", format!("eks.ListFargateProfiles.{name}"), max)
                }
                ["clusters", name, "fargate-profiles", profile] => {
                    ("DescribeFargateProfile", format!("eks.DescribeFargateProfile.{name}"), profile.to_string())
                }
                ["clusters", name, "pod-identity-associations"] => {
                    ("ListPodIdentityAssociations", format!("eks.ListPodIdentityAssociations.{name}"), max)
                }
                ["clusters", name, "pod-identity-associations", id] => (
                    "DescribePodIdentityAssociation",
                    format!("eks.DescribePodIdentityAssociation.{name}"),
                    id.to_string(),
                ),
                _ => return Err(format!("unknown EKS call {method} {path}")),
            };
            Ok((operation.to_string(), fixture, page, Protocol::RestJson, detail, Value::Null))
        }
        "ec2" | "iam" => {
            let form: HashMap<String, String> = form_urlencoded::parse(body).into_owned().collect();
            let action = form.get("Action").cloned().ok_or("query request with no Action")?;
            match (service, action.as_str()) {
                ("ec2", "DescribeInstances") => {
                    let mut ids: Vec<(usize, String)> = form
                        .iter()
                        .filter_map(|(k, v)| {
                            k.strip_prefix("InstanceId.").and_then(|n| n.parse().ok()).map(|n| (n, v.clone()))
                        })
                        .collect();
                    ids.sort();
                    let ids: Vec<String> = ids.into_iter().map(|(_, id)| id).collect();
                    let detail = format!("ids={}", ids.join(","));
                    Ok((action, "ec2.DescribeInstances".into(), 0, Protocol::Ec2, detail, json!({"ids": ids})))
                }
                ("iam", "GetInstanceProfile") => {
                    let name = form.get("InstanceProfileName").cloned().unwrap_or_default();
                    Ok((action, "iam.GetInstanceProfile".into(), 0, Protocol::Query, name, Value::Null))
                }
                _ => Err(format!("unknown {service} call {action}")),
            }
        }
        other => Err(format!("unknown service {other}")),
    }
}

/// The part of a fixture's page this call asked for.
pub fn select(call: &Call, page: &Value) -> Result<Value, String> {
    if let Some(by) = page.get("by") {
        return by
            .get(&call.detail)
            .cloned()
            .ok_or_else(|| format!("{} has no entry for {}", call.fixture, call.detail));
    }
    let mut page = page.clone();
    for (key, id) in [("services", "serviceArn"), ("tasks", "taskArn"), ("containerInstances", "containerInstanceArn")] {
        let Some(wanted) = call.request.get(key).and_then(Value::as_array) else { continue };
        if let Some(list) = page.get_mut(key).and_then(Value::as_array_mut) {
            list.retain(|item| wanted.contains(&item[id]));
        }
    }
    Ok(page)
}

/// EC2's and IAM's answers, in XML; None for everything else.
pub fn respond(call: &Call, page: &Value) -> Option<Response> {
    let body = match call.operation.as_str() {
        "DescribeInstances" => {
            let instances = page["instances"].as_object().cloned().unwrap_or_default();
            let items: String = call.request["ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| instances.contains_key(*id))
                .map(|id| {
                    let profile = match instances[id].as_str() {
                        Some(arn) => format!(
                            "<iamInstanceProfile><arn>{}</arn><id>AIPAHARNESS0000000001</id></iamInstanceProfile>",
                            xml(arn)
                        ),
                        None => String::new(),
                    };
                    format!(
                        "<item><reservationId>r-{0}</reservationId><ownerId>000000000000</ownerId><groupSet/>\
                         <instancesSet><item><instanceId>{0}</instanceId>{profile}</item></instancesSet></item>",
                        xml(id)
                    )
                })
                .collect();
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DescribeInstancesResponse \
                 xmlns=\"http://ec2.amazonaws.com/doc/2016-11-15/\">\
                 <requestId>00000000-0000-0000-0000-000000000000</requestId>\
                 <reservationSet>{items}</reservationSet></DescribeInstancesResponse>"
            )
        }
        "GetInstanceProfile" => {
            let roles: String = page["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|arn| {
                    format!(
                        "<member><Path>/</Path><RoleName>{}</RoleName><RoleId>AROAHARNESS0000000001</RoleId>\
                         <Arn>{}</Arn><CreateDate>2025-01-01T00:00:00Z</CreateDate></member>",
                        xml(arn.rsplit('/').next().unwrap_or(arn)),
                        xml(arn)
                    )
                })
                .collect();
            format!(
                "<GetInstanceProfileResponse xmlns=\"https://iam.amazonaws.com/doc/2010-05-08/\">\
                 <GetInstanceProfileResult><InstanceProfile><Path>/</Path>\
                 <InstanceProfileName>{0}</InstanceProfileName><InstanceProfileId>AIPAHARNESS0000000001</InstanceProfileId>\
                 <Arn>arn:aws:iam::000000000000:instance-profile/{0}</Arn><CreateDate>2025-01-01T00:00:00Z</CreateDate>\
                 <Roles>{roles}</Roles></InstanceProfile></GetInstanceProfileResult>\
                 <ResponseMetadata><RequestId>00000000-0000-0000-0000-000000000000</RequestId></ResponseMetadata>\
                 </GetInstanceProfileResponse>",
                xml(&call.detail)
            )
        }
        _ => return None,
    };
    Some((StatusCode::OK, [(header::CONTENT_TYPE, "text/xml")], body).into_response())
}
