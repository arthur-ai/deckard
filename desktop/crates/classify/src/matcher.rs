//! The matcher: evidence rows against the catalog (SPEC.md 6).
//!
//! Port of the matching half of ai-detection-spec v0.19.0's `bin/classify`, vendored at
//! `../vendor/classify.py`: `Registry`, `home_pattern`, `build_index`, `image_repo(s)`,
//! `tool_names`, `provenance`, `kind_rank`, `primary`, `release_key`, `describe` and
//! `classify`. No CLI and no telemetry. Where this disagrees with the vendored
//! conformance vectors it is wrong; the tests run every one of them.

use std::collections::{HashMap, HashSet};

use deckard_core::py;
use indexmap::IndexMap;
use regex::Regex;

use crate::{
    Row,
    document::{Agent, CatalogError, MATCH_MODES, Routes, py_repr},
};

/// A scan marker's kind (SPEC.md 5.2).
pub const SCAN_KIND: &str = "scan";
pub const SCAN_OK: &str = "ok";
pub const SCAN_ABSENT: &str = "absent";

/// Kinds read from an install record.
pub const INSTALL_KINDS: &[&str] =
    &["app", "brew", "deb", "ext", "jbplugin", "msix", "npm", "rpm", "uninstall", "vscodeext"];
/// Kinds whose `loc` is where the agent is installed.
pub const PATH_KINDS: &[&str] =
    &["app", "brew", "daemon", "desktop", "ext", "file", "jbplugin", "msix", "nmh", "npm", "port", "unit", "vscodeext"];

/// An `ext` row's provenance tokens. One ending in `:` carries a value.
const PROVENANCE: &[&str] = &["unreferenced", "sideloaded:"];

/// Where a pipx or uv tool lives, under a home.
const TOOL_LAYOUTS: &[&str] = &[
    "~/.local/pipx/venvs/",
    "~/.local/share/uv/tools/",
    "~/AppData/Local/pipx/pipx/venvs/",
    "~/AppData/Roaming/uv/tools/",
];

/// Every platform's home roots: (root, separator, one path component).
const ROOT_KINDS: &[(&str, &str, &str)] = &[
    (r"(?:/Users/[^/]+/|/home/[^/]+/|/root/)", "/", r"[^/]+"),
    (r"[A-Za-z]:[\\/]Users[\\/][^\\/]+[\\/]", r"[\\/]", r"[^\\/]+"),
];

/// The route vocabulary, derived from the catalog's routes.
pub struct Registry {
    pub routes: Routes,
    /// Route name to its match mode, in declaration order.
    pub match_mode: IndexMap<String, String>,
    pub retired: HashSet<String>,
    pub values_from: HashMap<String, String>,
    /// Kind to the routes the generic loop tries for it, in order. A `tool-dir` route's
    /// kind is registered with none.
    pub kind_routes: IndexMap<String, Vec<String>>,
    pub live_kinds: HashSet<String>,
}

impl Registry {
    pub fn new(routes: &Routes) -> Result<Self, CatalogError> {
        let mut match_mode = IndexMap::new();
        for (name, r) in &routes.routes {
            match_mode.insert(name.clone(), r.get("match").cloned().unwrap_or_default());
        }
        let unknown: Vec<String> = match_mode
            .iter()
            .filter(|(_, m)| !m.as_str().is_some_and(|m| MATCH_MODES.contains(&m)))
            .map(|(n, m)| format!("{n} declares {}", py_repr(m)))
            .collect();
        if !unknown.is_empty() {
            let mut modes: Vec<&str> = MATCH_MODES.to_vec();
            modes.sort();
            // A ValueError in the engine. Its schema check refuses the same catalog first,
            // as a configuration error, which is what this is reported as.
            return Err(CatalogError {
                configuration: true,
                message: format!(
                    "routes.yaml: unknown match mode: {}. This matcher implements {}",
                    unknown.join("; "),
                    modes.join(", ")
                ),
            });
        }
        let match_mode: IndexMap<String, String> =
            match_mode.into_iter().map(|(n, m)| (n, m.as_str().unwrap_or_default().to_string())).collect();
        let retired = routes.routes.iter().filter(|(_, r)| r.truthy("retired")).map(|(n, _)| n.clone()).collect();
        let values_from = routes
            .routes
            .iter()
            .filter(|(_, r)| r.truthy("values_from"))
            .map(|(n, r)| (n.clone(), r.str("values_from").unwrap_or_default().to_string()))
            .collect();
        let mut kind_routes: IndexMap<String, Vec<String>> = IndexMap::new();
        for (name, r) in &routes.routes {
            let kind = r.str("kind").unwrap_or_default().to_string();
            let entry = kind_routes.entry(kind).or_default();
            if match_mode[name] != "tool-dir" {
                entry.push(name.clone());
            }
        }
        let live_kinds =
            routes.routes.values().filter(|r| r.truthy("live")).filter_map(|r| r.str("kind")).map(String::from).collect();
        Ok(Self { routes: routes.clone(), match_mode, retired, values_from, kind_routes, live_kinds })
    }

    /// The `tool-dir` routes: those a pipx or uv tool directory can name.
    pub fn bridged(&self) -> Vec<&str> {
        self.match_mode.iter().filter(|(_, m)| *m == "tool-dir").map(|(n, _)| n.as_str()).collect()
    }
}

/// `rel`, a `/`-separated path below a home, as a regex below `root`.
fn under(root: &str, sep: &str, rel: &str) -> String {
    let parts: Vec<String> = rel.split('/').map(regex::escape).collect();
    format!("{root}{}", parts.join(sep))
}

/// Compile a `~/`-rooted catalog value into a regex over real paths (`home_pattern`).
pub fn home_pattern(value: &str, mode: &str) -> Regex {
    let rel = value.get(2..).unwrap_or_default();
    let alts: Vec<String> = if mode == "home-dir" {
        ROOT_KINDS.iter().map(|(root, sep, _)| format!("{}{sep}?", under(root, sep, rel))).collect()
    } else {
        ROOT_KINDS
            .iter()
            .map(|(root, sep, _)| {
                let tail = if value.ends_with('/') { String::new() } else { format!(r"(?:{sep}|\z)") };
                format!("{}{tail}", under(root, sep, rel))
            })
            .collect()
    };
    let pattern = if mode == "home-dir" {
        format!(r"^(?:{})\z", alts.join("|"))
    } else {
        format!("^(?:{})", alts.join("|"))
    };
    Regex::new(&pattern).expect("a home pattern compiles")
}

/// One tag string to its normalised repository (`image_repo`).
pub fn image_repo(tag: &str) -> String {
    let tag = py::strip(tag);
    let colon = tag.rfind(':').map_or(-1, |i| i as isize);
    let slash = tag.rfind('/').map_or(-1, |i| i as isize);
    let mut repo = if colon > slash { &tag[..colon as usize] } else { tag };
    for implicit in ["docker.io/", "index.docker.io/", "registry-1.docker.io/"] {
        if let Some(rest) = repo.strip_prefix(implicit) {
            repo = rest;
            break;
        }
    }
    if let Some(rest) = repo.strip_prefix("library/")
        && !rest.contains('/')
    {
        repo = rest;
    }
    repo.to_string()
}

/// Every repository a row's tags name (`image_repos`).
pub fn image_repos(tags: &str) -> Vec<String> {
    tags.split(',').filter(|t| !py::strip(t).is_empty()).map(image_repo).collect()
}

fn tool_dirs() -> &'static [Regex] {
    static DIRS: std::sync::OnceLock<Vec<Regex>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        ROOT_KINDS
            .iter()
            .map(|(root, sep, part)| {
                let layouts: Vec<String> = TOOL_LAYOUTS.iter().map(|lay| under("", sep, &lay[2..])).collect();
                Regex::new(&format!(r"^{root}(?:{})({part}){sep}?\z", layouts.join("|"))).expect("tool dirs compile")
            })
            .collect()
    })
}

/// The package each path names as a pipx or uv tool directory, in the order given.
pub fn tool_names<'a>(paths: &[&'a str]) -> Vec<&'a str> {
    let mut names = Vec::new();
    for path in paths {
        for pattern in tool_dirs() {
            if let Some(c) = pattern.captures(path) {
                names.push(c.get(1).unwrap().as_str());
                break;
            }
        }
    }
    names
}

/// An `ext` row's provenance token, or "".
pub fn provenance(row: &Row) -> &str {
    if row.kind != "ext" {
        return "";
    }
    let parts: Vec<&str> = row.extra.split(',').collect();
    let token = if parts.len() > 1 { py::strip(parts[parts.len() - 1]) } else { "" };
    let known = PROVENANCE.iter().any(|t| if t.ends_with(':') { token.starts_with(t) } else { token == *t });
    if known { token } else { "" }
}

/// Each row kind's place in the registry, by the first route that carries it.
pub fn kind_rank(routes: &Routes) -> HashMap<String, usize> {
    let mut rank = HashMap::new();
    for spec in routes.routes.values() {
        if let Some(kind) = spec.str("kind") {
            let next = rank.len();
            rank.entry(kind.to_string()).or_insert(next);
        }
    }
    rank
}

/// `ver`'s leading dotted numbers (`release_key`): up to 16 components of 1 to 18 digits
/// each, after an optional `v`. ASCII digits only; Python's `\d` also reads other scripts'.
pub fn release_key(ver: &str) -> Vec<u64> {
    let bytes = ver.as_bytes();
    let mut i = usize::from(bytes.first() == Some(&b'v'));
    let run = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let parse = |from: usize, len: usize| ver[from..from + len].parse::<u64>().unwrap();
    let first = run(i);
    if !(1..=18).contains(&first) {
        return Vec::new();
    }
    let mut out = vec![parse(i, first)];
    i += first;
    while out.len() < 16 && bytes.get(i) == Some(&b'.') {
        let len = run(i + 1);
        if !(1..=18).contains(&len) {
            break;
        }
        out.push(parse(i + 1, len));
        i += 1 + len;
    }
    out
}

/// The index of the row that speaks for a finding (`primary`).
pub fn primary(rows: &[&Row], rank: &HashMap<String, usize>, superseded: &[bool], live: &HashSet<String>) -> usize {
    let releases: Vec<Vec<u64>> = rows.iter().map(|r| release_key(&r.ver)).collect();
    let width = releases.iter().map(Vec::len).max().unwrap_or(0);
    let key = |i: usize| {
        let row = rows[i];
        let kind = row.kind.as_str();
        let mut release: Vec<i128> = releases[i].iter().map(|n| -i128::from(*n)).collect();
        release.resize(width, 0);
        (
            live.contains(kind),
            provenance(row) == "unreferenced",
            !INSTALL_KINDS.contains(&kind),
            superseded[i],
            *rank.get(kind).unwrap_or(&rank.len()),
            releases[i].is_empty(),
            release,
            i,
        )
    };
    (0..rows.len()).min_by_key(|&i| key(i)).expect("a finding has a row")
}

/// `describe`: the primary row, its version, and its path where its kind carries one.
pub struct Described {
    pub primary: usize,
    pub version: Option<String>,
    pub path: Option<String>,
}

pub fn describe(rows: &[&Row], rank: &HashMap<String, usize>, superseded: &[bool], live: &HashSet<String>) -> Described {
    let i = primary(rows, rank, superseded, live);
    let row = rows[i];
    Described {
        primary: i,
        version: (!row.ver.is_empty()).then(|| row.ver.clone()),
        path: (PATH_KINDS.contains(&row.kind.as_str()) && !row.loc.is_empty()).then(|| row.loc.clone()),
    }
}

/// What a catalog identifier carries when it matches: its agent, and which identifier.
#[derive(Debug, Clone)]
pub struct Meta {
    pub id: String,
    pub name: serde_json::Value,
    pub classification: serde_json::Value,
    pub route: String,
    pub value: String,
    pub superseded: bool,
}

/// `build_index`: every catalog identifier, by how its route matches.
pub struct Index {
    pub metas: Vec<Meta>,
    exact: HashMap<(String, String), usize>,
    prefix: Vec<(String, String, usize)>,
    glob: Vec<(Regex, String, usize)>,
}

impl Index {
    pub fn build(agents: &[Agent], registry: &Registry) -> Self {
        let mut index = Index { metas: Vec::new(), exact: HashMap::new(), prefix: Vec::new(), glob: Vec::new() };
        for agent in agents {
            for (route, mode) in &registry.match_mode {
                if registry.retired.contains(route) {
                    continue;
                }
                let src = registry.values_from.get(route).unwrap_or(route);
                for value in agent.values.get(src).map(Vec::as_slice).unwrap_or_default() {
                    let meta = Meta {
                        id: agent.id.clone(),
                        name: agent.name.clone(),
                        classification: agent.classification.clone(),
                        route: src.clone(),
                        value: value.clone(),
                        superseded: agent.superseded.contains(&(src.clone(), value.clone())),
                    };
                    index.metas.push(meta);
                    let m = index.metas.len() - 1;
                    match mode.as_str() {
                        "exact" | "tool-dir" => {
                            index.exact.insert((route.clone(), value.clone()), m);
                        }
                        "prefix" => index.prefix.push((value.clone(), route.clone(), m)),
                        "exact-normalised" => {
                            index.exact.insert((route.clone(), image_repo(value)), m);
                        }
                        _ => index.glob.push((home_pattern(value, mode), route.clone(), m)),
                    }
                }
            }
        }
        index
    }

    fn exact(&self, route: &str, value: &str) -> Option<usize> {
        self.exact.get(&(route.to_string(), value.to_string())).copied()
    }
}

/// `classify`'s six answers, by row index; a finding lists (meta, row) pairs in the order
/// the rows arrived, and findings are in the order each agent was first proved.
#[derive(Debug, Default)]
pub struct Classified {
    pub findings: IndexMap<String, Vec<(usize, usize)>>,
    pub unmatched: Vec<usize>,
    pub gaps: Vec<usize>,
    pub scans: Vec<usize>,
    pub absences: Vec<usize>,
    pub dropped: Vec<usize>,
}

/// Match rows against the catalog (`classify`).
pub fn classify(rows: &[Row], index: &Index, registry: &Registry) -> Classified {
    let bridged = registry.bridged();
    let tool_kinds: HashSet<&str> =
        bridged.iter().filter_map(|r| registry.routes.routes[*r].str("kind")).collect();
    let mut out = Classified::default();
    for (i, row) in rows.iter().enumerate() {
        let (kind, ident, loc) = (row.kind.as_str(), row.id.as_str(), row.loc.as_str());
        let mut hit: Option<usize> = None;

        if kind == SCAN_KIND {
            match row.extra.as_str() {
                SCAN_OK => out.scans.push(i),
                SCAN_ABSENT => out.absences.push(i),
                _ => out.gaps.push(i),
            }
            continue;
        }

        if tool_kinds.contains(kind) {
            for name in tool_names(&[ident, loc]) {
                hit = bridged.iter().find_map(|r| index.exact(r, name));
                if hit.is_some() {
                    break;
                }
            }
        }

        let routes = registry.kind_routes.get(kind).map(Vec::as_slice).unwrap_or_default();
        if hit.is_none() {
            'normalised: for route in routes {
                if registry.match_mode[route] != "exact-normalised" {
                    continue;
                }
                for repo in image_repos(ident) {
                    if let Some(m) = index.exact(route, &repo) {
                        hit = Some(m);
                        break 'normalised;
                    }
                }
            }
        }

        if hit.is_none() {
            for route in routes {
                if let Some(m) = index.exact(route, ident) {
                    hit = Some(m);
                    break;
                }
                if let Some((_, _, m)) = index.prefix.iter().find(|(pre, r, _)| r == route && ident.starts_with(pre.as_str())) {
                    hit = Some(*m);
                    break;
                }
                if let Some((_, _, m)) =
                    index.glob.iter().find(|(p, r, _)| r == route && (p.is_match(ident) || p.is_match(loc)))
                {
                    hit = Some(*m);
                    break;
                }
            }
        }

        match hit {
            Some(m) => out.findings.entry(index.metas[m].id.clone()).or_default().push((m, i)),
            None if registry.kind_routes.contains_key(kind) => out.unmatched.push(i),
            None => out.dropped.push(i),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_keys_read_like_pythons() {
        assert_eq!(release_key("2.1.317"), vec![2, 1, 317]);
        assert_eq!(release_key("v2.0.0-beta2"), vec![2, 0, 0]);
        assert_eq!(release_key("2.1.292-1"), vec![2, 1, 292]);
        assert_eq!(release_key(""), Vec::<u64>::new());
        assert_eq!(release_key("abc"), Vec::<u64>::new());
        assert_eq!(release_key("1234567890123456789"), Vec::<u64>::new());
        assert_eq!(release_key("1.1234567890123456789"), vec![1]);
        assert_eq!(release_key("1.2."), vec![1, 2]);
        assert_eq!(release_key("v"), Vec::<u64>::new());
    }

    #[test]
    fn images_normalise() {
        assert_eq!(image_repo("ghcr.io/x/y:v1"), "ghcr.io/x/y");
        assert_eq!(image_repo("localhost:5000/foo"), "localhost:5000/foo");
        assert_eq!(image_repo("docker.io/library/alpine:3"), "alpine");
        assert_eq!(image_repo("public.ecr.aws/docker/library/python:3.12"), "public.ecr.aws/docker/library/python");
    }
}
