//! One record per host that called an inference provider. Port of
//! `discovery/network/records.py`.

use chrono::{DateTime, FixedOffset};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use deckard_core::{scan::Record, time::pydantic_datetime};

use super::{extractor::Extracted, hosts::InferenceDestination, named};

const MAX_DESTINATIONS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Instance,
    Eni,
    Ip,
}

impl Kind {
    fn value(self) -> &'static str {
        match self {
            Kind::Instance => "instance",
            Kind::Eni => "eni",
            Kind::Ip => "ip",
        }
    }
}

struct Calls {
    provider: String,
    count: usize,
}

struct TrafficSource {
    scope: String,
    kind: Kind,
    instance: String,
    resource_id: String,
    vpc_id: String,
    destinations: IndexMap<String, Calls>,
    first_seen: Option<DateTime<FixedOffset>>,
    last_seen: Option<DateTime<FixedOffset>>,
}

impl TrafficSource {
    fn external_id(&self) -> String {
        let mut parts = vec![self.scope.as_str(), self.kind.value()];
        if self.kind == Kind::Ip {
            parts.push(&self.instance);
        }
        parts.push(&self.resource_id);
        parts.join("/")
    }

    fn label(&self) -> String {
        if self.kind == Kind::Ip { format!("{} in {}", self.resource_id, self.instance) } else { self.resource_id.clone() }
    }

    fn providers(&self) -> Vec<String> {
        let mut p: Vec<String> = self.destinations.values().map(|c| c.provider.clone()).collect();
        p.sort();
        p.dedup();
        p
    }
}

/// `min(filter(None, (a, b)))`: the earlier, the first on a tie.
pub fn earliest(a: Option<DateTime<FixedOffset>>, b: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
    match a {
        Some(a) if a <= b => a,
        _ => b,
    }
}

/// `max(filter(None, (a, b)))`: the later, the first on a tie.
pub fn latest(a: Option<DateTime<FixedOffset>>, b: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
    match a {
        Some(a) if a >= b => a,
        _ => b,
    }
}

/// `TrafficSources`.
pub struct TrafficSources {
    region: String,
    sources: IndexMap<(String, Kind, String, String), TrafficSource>,
    pub unplaced: usize,
}

impl TrafficSources {
    pub fn new(region: &str) -> Self {
        TrafficSources { region: region.to_string(), sources: IndexMap::new(), unplaced: 0 }
    }

    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn add(&mut self, line: &Extracted, destination: &InferenceDestination, seen_at: DateTime<FixedOffset>) {
        let scope =
            if line.account_id.is_empty() { self.region.clone() } else { format!("{}/{}", line.account_id, self.region) };
        let (kind, instance, resource_id) = if !line.instance_id.is_empty() {
            (Kind::Instance, line.instance_id.clone(), line.instance_id.clone())
        } else if !line.interface_id.is_empty() && line.interface_id != "-" {
            (Kind::Eni, line.interface_id.clone(), line.interface_id.clone())
        } else if !line.vpc_id.is_empty() {
            (Kind::Ip, line.vpc_id.clone(), line.src.clone())
        } else {
            self.unplaced += 1;
            return;
        };
        let source = self.sources.entry((scope.clone(), kind, instance.clone(), resource_id.clone())).or_insert_with(|| {
            TrafficSource {
                scope,
                kind,
                instance,
                resource_id,
                vpc_id: String::new(),
                destinations: IndexMap::new(),
                first_seen: None,
                last_seen: None,
            }
        });
        if source.vpc_id.is_empty() {
            source.vpc_id = line.vpc_id.clone();
        }
        let host = deckard_core::py::strip(&line.dest).to_lowercase().trim_end_matches('.').to_string();
        source.destinations.entry(host).or_insert_with(|| Calls { provider: destination.provider.clone(), count: 0 }).count += 1;
        let when = line.timestamp.unwrap_or(seen_at);
        source.first_seen = Some(earliest(source.first_seen, when));
        source.last_seen = Some(latest(source.last_seen, when));
    }

    pub fn records(&self, vendor: &str) -> Vec<Record> {
        let ec2 = Regex::new(r"^i-[0-9a-f]{8,17}$").unwrap();
        self.sources
            .values()
            .map(|s| {
                let mut ranked: Vec<(&String, &Calls)> = s.destinations.iter().collect();
                ranked.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(b.0)));
                let destinations: Vec<Value> = ranked
                    .iter()
                    .take(MAX_DESTINATIONS)
                    .map(|(host, calls)| json!({"host": host, "provider": calls.provider}))
                    .collect();
                let runs_on = if s.kind == Kind::Instance && ec2.is_match(&s.resource_id) { "aws" } else { "unknown" };
                network_record(NetworkRecord {
                    external_id: s.external_id(),
                    name: format!("{} calling {}", s.label(), named(&s.providers())),
                    last_seen: s.last_seen.expect("a source is made by a call"),
                    runs_on,
                    vendor,
                    instance: &s.instance,
                    scope: &s.scope,
                    kind: s.kind.value(),
                    resource_id: &s.resource_id,
                    host_name: &s.resource_id,
                    host_group: &s.vpc_id,
                    destinations,
                })
            })
            .collect()
    }

    /// `calls_by_provider`.
    pub fn calls_by_provider(&self) -> std::collections::BTreeMap<String, usize> {
        let mut counts = std::collections::BTreeMap::new();
        for s in self.sources.values() {
            for p in s.providers() {
                *counts.entry(p).or_insert(0) += 1;
            }
        }
        counts
    }
}

/// The fields of a `NetworkAgentCreationSource` record.
pub struct NetworkRecord<'a> {
    pub external_id: String,
    pub name: String,
    pub last_seen: DateTime<FixedOffset>,
    pub runs_on: &'a str,
    pub vendor: &'a str,
    pub instance: &'a str,
    pub scope: &'a str,
    pub kind: &'a str,
    pub resource_id: &'a str,
    pub host_name: &'a str,
    /// Empty for none.
    pub host_group: &'a str,
    pub destinations: Vec<Value>,
}

/// A network record as `model_dump(mode="json", exclude_none=True)` writes it.
pub fn network_record(r: NetworkRecord<'_>) -> Record {
    let mut observations = json!({
        "occurrences": [],
        "host_name": r.host_name,
        "permissions": [],
        "service_names": [],
    });
    if !r.host_group.is_empty() {
        observations["host_group"] = json!(r.host_group);
    }
    Record::Agent(json!({
        "external_id": r.external_id,
        "name": r.name,
        "last_seen": pydantic_datetime(r.last_seen),
        "runs_on": r.runs_on,
        "creation_source": {
            "vendor": r.vendor,
            "address": {
                "instance": r.instance,
                "scope": r.scope,
                "resource_kind": r.kind,
                "resource_id": r.resource_id,
            },
            "observations": observations,
            "type": "NETWORK",
            "destinations": r.destinations,
        },
    }))
}
