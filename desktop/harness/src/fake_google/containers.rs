//! The Cloud Run, GKE and Resource Manager calls the gcp_containers connector makes.
//!
//! FIXTURES, in the project's folder: `run.services.json` (v2, every location),
//! `run.locations.json` (v1), `run.jobs.<region>.json` (v2), `container.clusters.json`
//! (not paged) and `project.json`, each in the shape `answer` reads. A cluster's
//! `endpoint` and CA are the fake Kubernetes' placeholders (see `fake_k8s`).

use std::collections::HashMap;

use axum::{http::Method, response::Response};
use regex::Regex;

use super::{answer, record, unauthenticated};
use crate::fake_aws::State;

pub fn handle(
    state: &State,
    method: &Method,
    host: &str,
    path: &str,
    query: &HashMap<String, String>,
    identity: Option<&str>,
) -> Option<Response> {
    if method != Method::GET {
        return None;
    }
    let file = match host {
        "run.googleapis.com" => {
            let services = Regex::new(r"^/v2/projects/([^/]+)/locations/-/services$").unwrap();
            let locations = Regex::new(r"^/v1/projects/([^/]+)/locations$").unwrap();
            let jobs = Regex::new(r"^/v2/projects/([^/]+)/locations/([^/]+)/jobs$").unwrap();
            if let Some(c) = services.captures(path) {
                format!("{}/run.services.json", &c[1])
            } else if let Some(c) = locations.captures(path) {
                format!("{}/run.locations.json", &c[1])
            } else {
                let c = jobs.captures(path)?;
                format!("{}/run.jobs.{}.json", &c[1], &c[2])
            }
        }
        "container.googleapis.com" => {
            let clusters = Regex::new(r"^/v1/projects/([^/]+)/locations/-/clusters$").unwrap();
            format!("{}/container.clusters.json", &clusters.captures(path)?[1])
        }
        "cloudresourcemanager.googleapis.com" => {
            let project = Regex::new(r"^/v1/projects/([^/]+)$").unwrap();
            format!("{}/project.json", &project.captures(path)?[1])
        }
        _ => return None,
    };
    let mut params: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    params.sort();
    record(state, format!("gcp {} GET {host}{path} {}", identity.unwrap_or("-"), params.join(" ")));
    if identity.is_none() {
        return Some(unauthenticated());
    }
    let token = query.get("pageToken").cloned().unwrap_or_default();
    Some(answer(state, &file, &token, "nextPageToken"))
}
