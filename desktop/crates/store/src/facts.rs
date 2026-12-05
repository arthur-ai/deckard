//! What an agent is, and where: the facts the list and the detail pane show.
//!
//! Port of `facts()` in the Compose viewer (`docker-compose/viewer/public/app.js`). On a
//! machine an agent is where it's installed, on its host; in a cloud it's the account or
//! project and region, which people recognise, over the resource's own ID, which they
//! mostly don't.

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Occurrence {
    pub kind: Option<String>,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Facts {
    /// The catalog's classification: "Coding agent", "Personal agent", ...
    pub kind: Option<String>,
    pub where_: String,
    pub where_sub: String,
    pub runs_on: Option<String>,
    pub platform: Option<String>,

    // Where it is
    pub install_path: Option<String>,
    pub host: Option<String>,
    pub host_group: Option<String>,
    pub os_version: Option<String>,
    pub assigned_user: Option<String>,
    /// The cloud account or project; never set for an endpoint, where `instance` is the
    /// machine's device ID.
    pub account: Option<String>,
    pub scope: Option<String>,
    /// The resource's own ID, when it says more than the install path.
    pub resource: Option<String>,
    pub resource_kind: Option<String>,

    // What it is
    pub version: Option<String>,
    pub previous_version: Option<String>,
    pub permissions: Vec<String>,
    pub services: Vec<String>,
    pub occurrences: Vec<Occurrence>,
    /// When the source itself last saw it, as opposed to when a scan reported it.
    pub source_last_seen: Option<String>,
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn list(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| match x {
                    Value::String(s) => Some(s.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `/home/<user>/...` and `/Users/<user>/...` as `~/...`.
pub fn tilde(p: &str) -> String {
    for prefix in ["/home/", "/Users/"] {
        if let Some(rest) = p.strip_prefix(prefix) {
            return match rest.find('/') {
                Some(i) if i > 0 => format!("~{}", &rest[i..]),
                None if !rest.is_empty() => "~".to_string(),
                _ => p.to_string(),
            };
        }
    }
    p.to_string()
}

impl Facts {
    pub fn of(external_id: &str, agent: &Value) -> Self {
        let null = Value::Null;
        let cs = agent.get("creation_source").unwrap_or(&null);
        let obs = cs.get("observations").unwrap_or(&null);
        let addr = cs.get("address").unwrap_or(&null);
        let runs_on = text(agent, "runs_on");
        let endpoint = text(cs, "type").as_deref() == Some("ENDPOINT") || runs_on.as_deref() == Some("endpoint");

        let install_path = text(obs, "install_path");
        let host = text(obs, "host_name");
        let assigned_user = text(obs, "assigned_user");
        let instance = text(addr, "instance");
        let scope = text(addr, "scope");
        let resource_id = text(addr, "resource_id");
        let services = list(obs, "service_names");

        let cloud_place = [instance.clone(), scope.clone()].into_iter().flatten().collect::<Vec<_>>().join(" / ");
        let resource = resource_id
            .clone()
            .or_else(|| services.first().cloned())
            .unwrap_or_else(|| external_id.to_string());
        let (where_, where_sub) = if endpoint || install_path.is_some() {
            (
                install_path.as_deref().map(tilde).unwrap_or_else(|| resource.clone()),
                [host.clone(), assigned_user.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
            )
        } else if !cloud_place.is_empty() {
            (cloud_place, resource)
        } else {
            (resource, String::new())
        };

        let occurrences = obs
            .get("occurrences")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|o| Occurrence { kind: text(o, "kind"), path: text(o, "path"), version: text(o, "version") })
                    .collect()
            })
            .unwrap_or_default();

        Facts {
            kind: text(obs, "classification"),
            where_,
            where_sub,
            platform: text(agent, "platform"),
            install_path: install_path.clone(),
            host,
            host_group: text(obs, "host_group"),
            os_version: text(obs, "os_version"),
            assigned_user,
            account: if text(cs, "type").as_deref() != Some("ENDPOINT") { instance } else { None },
            scope,
            resource: resource_id.filter(|r| Some(r) != install_path.as_ref()),
            resource_kind: text(addr, "resource_kind"),
            version: text(obs, "version"),
            previous_version: text(obs, "previous_version"),
            permissions: list(obs, "permissions"),
            services,
            occurrences,
            source_last_seen: text(agent, "last_seen"),
            runs_on,
        }
    }

    /// `runs_on` as people say it.
    pub fn runs_on_label(&self) -> Option<String> {
        self.runs_on.as_deref().map(|r| {
            match r {
                "aws" => "AWS",
                "gcp" => "GCP",
                "azure" => "Azure",
                "endpoint" => "Endpoint",
                "unknown" => "Unknown",
                other => other,
            }
            .to_string()
        })
    }
}
