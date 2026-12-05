//! Matching one machine's evidence rows against the agent catalog.
//!
//! Port of Arthur Engine 2.1.1161's `discovery/catalog.py` (`Matcher`, `Finding`,
//! `MatchResult`) and the matcher it wraps, ai-detection-spec v0.19.0's `bin/classify`
//! (`matcher`). The catalog, the conformance vectors and the evidence schema are vendored
//! exactly as the engine vendors them, in `../vendor`, and embedded.

pub mod document;
pub mod matcher;

use std::collections::{HashMap, HashSet};

use deckard_core::py;
use document::{CatalogError, py_str, truthy};
use indexmap::IndexMap;
use matcher::{Classified, Index, PATH_KINDS, Registry};
use sha2::{Digest, Sha256};

/// The catalog the vendored spec release attaches: what a source with no catalog of its
/// own matches against.
pub const CATALOG_JSON: &str = include_str!("../vendor/catalog.json");
/// The spec's conformance vectors.
pub const VECTORS_JSON: &str = include_str!("../vendor/vectors.json");
/// The spec's evidence schema, which the envelope applies to each row.
pub const EVIDENCE_SCHEMA_JSON: &str = include_str!("../vendor/evidence.schema.json");
/// Which spec release is vendored.
pub const VERSION: &str = include_str!("../vendor/VERSION");

/// One evidence row (SPEC.md 5.1). A member a row omits reads as the empty string.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub kind: String,
    pub id: String,
    pub ver: String,
    pub loc: String,
    pub extra: String,
    pub perms: String,
}

/// One place a row found the agent (`AgentOccurrence`, before the record model rewrites
/// a home directory as `~`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Occurrence {
    pub kind: Option<String>,
    pub path: Option<String>,
    pub version: Option<String>,
}

/// `_occurrence`: the row's kind, its path where it shows one, and its version.
pub fn occurrence(row: &Row) -> Occurrence {
    let path = if PATH_KINDS.contains(&row.kind.as_str()) {
        (!row.loc.is_empty()).then(|| row.loc.clone())
    } else if row.kind == "proc" && (row.loc.contains('/') || row.loc.contains('\\')) {
        Some(row.loc.clone())
    } else {
        None
    };
    Occurrence {
        kind: (!row.kind.is_empty()).then(|| row.kind.clone()),
        path,
        version: (!row.ver.is_empty()).then(|| row.ver.clone()),
    }
}

/// One catalog identifier that matched, and the row that speaks for it.
#[derive(Debug, Clone)]
pub struct IdentifierMatch {
    pub route: String,
    pub value: String,
    pub kind: String,
    pub id: String,
    pub version: Option<String>,
    pub path: Option<String>,
    pub occurrences: Vec<Occurrence>,
}

/// One agent on one device, with every row that proved it.
#[derive(Debug, Clone)]
pub struct Finding {
    pub agent_id: String,
    pub name: String,
    pub classification: String,
    pub evidence: Vec<Row>,
    /// Each evidence row's index into the rows matched.
    pub evidence_rows: Vec<usize>,
    pub identifiers: Vec<IdentifierMatch>,
    pub occurrences: Vec<Occurrence>,
    pub primary_kind: String,
    pub primary_id: String,
    pub version: Option<String>,
    pub install_path: Option<String>,
    pub permissions: Vec<String>,
    pub running: bool,
    pub superseded: Vec<String>,
    pub only_superseded: bool,
}

/// What one device's payload turned out to hold.
#[derive(Debug, Clone)]
pub struct MatchResult {
    pub findings: Vec<Finding>,
    pub gaps: Vec<Row>,
    pub scans: Vec<Row>,
    pub absences: Vec<Row>,
    /// Indices of the gap, scan and absence rows, in the order given.
    pub gap_rows: Vec<usize>,
    pub scan_rows: Vec<usize>,
    pub absence_rows: Vec<usize>,
    pub unmatched: usize,
    pub dropped: usize,
    pub rows_total: usize,
}

impl MatchResult {
    /// True when no branch was left unread.
    pub fn complete(&self) -> bool {
        self.gaps.is_empty()
    }

    /// The newest `ver` across scan rows, as unix seconds.
    pub fn scanned_at(&self) -> Option<i128> {
        self.scans.iter().chain(&self.gaps).chain(&self.absences).filter_map(|r| py::int(&r.ver)).max()
    }
}

/// The catalog, loaded once and reused across every device in a scan.
pub struct Matcher {
    registry: Registry,
    index: Index,
    rank: HashMap<String, usize>,
    agent_count: usize,
    catalog_sha: String,
}

impl Matcher {
    /// From a config-supplied catalog document, or the vendored one when none is given
    /// (`Matcher.from_source`).
    pub fn from_source(catalog_json: Option<&str>) -> Result<Self, CatalogError> {
        let source = catalog_json.filter(|s| !s.is_empty()).unwrap_or(CATALOG_JSON);
        let doc = document::read(source)?;
        let registry = Registry::new(&doc.routes)?;
        let index = Index::build(&doc.agents, &registry);
        let rank = matcher::kind_rank(&doc.routes);
        let digest = Sha256::digest(source.as_bytes());
        let catalog_sha = digest.iter().map(|b| format!("{b:02x}")).collect::<String>()[..12].to_string();
        Ok(Self { registry, index, rank, agent_count: doc.agents.len(), catalog_sha })
    }

    /// First 12 hex of sha256 over the catalog's source bytes.
    pub fn catalog_sha(&self) -> &str {
        &self.catalog_sha
    }

    pub fn agent_count(&self) -> usize {
        self.agent_count
    }

    pub fn live_kinds(&self) -> &HashSet<String> {
        &self.registry.live_kinds
    }

    /// Classify one device's payload.
    pub fn match_rows(&self, rows: &[Row]) -> MatchResult {
        let Classified { findings, unmatched, gaps, scans, absences, dropped } =
            matcher::classify(rows, &self.index, &self.registry);
        let mut built: Vec<Finding> = findings.iter().map(|(agent, evidence)| self.build(agent, evidence, rows)).collect();
        built.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        if !dropped.is_empty() {
            log::warn!(
                "{} row(s) carried a kind absent from the route registry and were dropped by the matcher; \
                 a route is missing from the catalog",
                dropped.len()
            );
        }
        let pick = |idx: &[usize]| idx.iter().map(|&i| rows[i].clone()).collect::<Vec<_>>();
        MatchResult {
            findings: built,
            gaps: pick(&gaps),
            scans: pick(&scans),
            absences: pick(&absences),
            gap_rows: gaps,
            scan_rows: scans,
            absence_rows: absences,
            unmatched: unmatched.len(),
            dropped: dropped.len(),
            rows_total: rows.len(),
        }
    }

    fn build(&self, agent_id: &str, evidence: &[(usize, usize)], rows: &[Row]) -> Finding {
        let live = &self.registry.live_kinds;
        let evidence_rows: Vec<&Row> = evidence.iter().map(|&(_, r)| &rows[r]).collect();
        let meta = &self.index.metas[evidence[0].0];
        let flags: Vec<bool> = evidence.iter().map(|&(m, _)| self.index.metas[m].superseded).collect();
        let described = matcher::describe(&evidence_rows, &self.rank, &flags, live);
        let primary = evidence_rows[described.primary];
        let permissions =
            primary.perms.split(',').map(py::strip).filter(|p| !p.is_empty()).map(String::from).collect();

        // Each identifier, in the order it first appears, with its speaking row.
        let mut groups: IndexMap<(String, String), Vec<usize>> = IndexMap::new();
        for (i, &(m, _)) in evidence.iter().enumerate() {
            let hit = &self.index.metas[m];
            groups.entry((hit.route.clone(), hit.value.clone())).or_default().push(i);
        }
        let identifiers = groups
            .into_iter()
            .map(|((route, value), members)| {
                let group: Vec<&Row> = members.iter().map(|&i| evidence_rows[i]).collect();
                let group_flags: Vec<bool> = members.iter().map(|&i| flags[i]).collect();
                let d = matcher::describe(&group, &self.rank, &group_flags, live);
                let speaker = group[d.primary];
                IdentifierMatch {
                    route,
                    value,
                    kind: speaker.kind.clone(),
                    id: speaker.id.clone(),
                    version: d.version,
                    path: d.path,
                    occurrences: group.iter().map(|r| occurrence(r)).collect(),
                }
            })
            .collect();

        Finding {
            agent_id: agent_id.to_string(),
            name: if truthy(&meta.name) { py_str(&meta.name) } else { agent_id.to_string() },
            classification: if truthy(&meta.classification) { py_str(&meta.classification) } else { String::new() },
            evidence: evidence_rows.iter().map(|r| (*r).clone()).collect(),
            evidence_rows: evidence.iter().map(|&(_, r)| r).collect(),
            identifiers,
            occurrences: evidence_rows.iter().map(|r| occurrence(r)).collect(),
            primary_kind: primary.kind.clone(),
            primary_id: primary.id.clone(),
            version: described.version,
            install_path: described.path,
            permissions,
            running: evidence_rows.iter().any(|r| live.contains(&r.kind)),
            superseded: evidence_rows.iter().zip(&flags).filter(|(_, f)| **f).map(|(r, _)| r.id.clone()).collect(),
            only_superseded: flags.iter().all(|f| *f),
        }
    }
}
