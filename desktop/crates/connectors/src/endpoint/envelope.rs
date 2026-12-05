//! The payload itself: a JSON array of evidence rows (SPEC.md 5), checked against the
//! spec's evidence schema.
//!
//! Port of `read_document` and the row checks in the engine's
//! `discovery/endpoint/envelope.py`. The `arthur1.` frame an MDM carries is not ported:
//! the local source reads the unframed file. The messages are the engine's, since a
//! refused payload's message is what the scan outcome carries.

use std::sync::LazyLock;

use deckard_classify::{EVIDENCE_SCHEMA_JSON, Row};
use deckard_core::py;
use regex::Regex;
use serde_json::Value;

use deckard_core::pyjson::{self, PyValue};

/// Three orders of magnitude above a measured payload.
pub const MAX_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// What a payload turned out to be. `rows` is set only when it was read.
#[derive(Debug, Clone)]
pub enum Envelope {
    Ok {
        rows: Vec<Row>,
        /// Members the rows carried that the spec does not name, left unread.
        ignored: Vec<String>,
    },
    Malformed(String),
}

/// The row rules, read off the vendored evidence schema as the engine reads them.
struct Rules {
    /// Held to `MEMBERS` by a test.
    #[cfg_attr(not(test), allow(dead_code))]
    members: Vec<String>,
    required: Vec<String>,
    kind: Regex,
    scan_kind: String,
    scan_required: Vec<String>,
    scan_ver: Regex,
    outcome_words: Vec<String>,
    outcome_patterns: Vec<Regex>,
}

/// A schema pattern as Python's `re.search` reads it here: anchored with `^` and `$`,
/// where `$` also matches before one trailing newline. Rust's `$` does not, so each
/// pattern is tried on the value and, when it ends in `\n`, on the value without it.
fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the vendored schema's patterns compile")
}

fn search(re: &Regex, value: &str) -> bool {
    re.is_match(value) || value.strip_suffix('\n').is_some_and(|v| re.is_match(v))
}

static RULES: LazyLock<Rules> = LazyLock::new(|| {
    let schema: Value = serde_json::from_str(EVIDENCE_SCHEMA_JSON).expect("the vendored schema is JSON");
    let row = &schema["$defs"]["row"];
    let strings = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
    };
    let outcomes = schema["$defs"]["scan_outcome"]["anyOf"].as_array().cloned().unwrap_or_default();
    Rules {
        members: row["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default(),
        required: strings(&row["required"]),
        kind: compile(row["properties"]["kind"]["pattern"].as_str().unwrap_or_default()),
        scan_kind: row["if"]["properties"]["kind"]["const"].as_str().unwrap_or_default().to_string(),
        scan_required: strings(&row["then"]["required"]),
        scan_ver: compile(row["then"]["properties"]["ver"]["pattern"].as_str().unwrap_or_default()),
        outcome_words: outcomes.iter().flat_map(|o| strings(&o["enum"])).collect(),
        outcome_patterns: outcomes.iter().filter_map(|o| o["pattern"].as_str()).map(compile).collect(),
    }
});

/// The spec's member order: `serde_json` sorts the schema's keys, so the six are named
/// here, and a test holds them to the schema's.
const MEMBERS: [&str; 6] = ["kind", "id", "ver", "loc", "extra", "perms"];

/// Python's repr of a list of strings.
fn repr_list<S: AsRef<str>>(items: &[S]) -> String {
    format!("[{}]", items.iter().map(|s| py::repr(s.as_ref())).collect::<Vec<_>>().join(", "))
}

/// The first 40 characters, as `s[:40]` slices.
fn head(s: &str) -> String {
    s.chars().take(40).collect()
}

/// `_row_problem`: why a row is not one the evidence schema admits, or None.
fn row_problem(row: &PyValue) -> Option<String> {
    let rules = &*RULES;
    let PyValue::Dict(row) = row else {
        return Some(format!("is {}, expected an object", row.type_name()));
    };
    let missing: Vec<&String> = rules.required.iter().filter(|m| !row.contains_key(*m)).collect();
    if !missing.is_empty() {
        return Some(format!("is missing {}", repr_list(&missing)));
    }
    let mut bad: Vec<&String> = row.iter().filter(|(_, v)| !matches!(v, PyValue::Str(_))).map(|(k, _)| k).collect();
    if !bad.is_empty() {
        bad.sort();
        return Some(format!("has non-string member(s): {}", repr_list(&bad)));
    }
    let get = |k: &str| match row.get(k) {
        Some(PyValue::Str(s)) => s.as_str(),
        _ => "",
    };
    let kind = get("kind");
    if !search(&rules.kind, kind) {
        return Some(format!("has kind {}, which is not a kind name", py::repr(&head(kind))));
    }
    if kind == rules.scan_kind {
        let missing: Vec<&String> = rules.scan_required.iter().filter(|m| !row.contains_key(*m)).collect();
        if !missing.is_empty() {
            return Some(format!("is a scan marker missing {}", repr_list(&missing)));
        }
        let ver = get("ver");
        if !search(&rules.scan_ver, ver) {
            return Some(format!("is a scan marker whose ver {} is not unix seconds", py::repr(&head(ver))));
        }
        let outcome = get("extra");
        if !rules.outcome_words.iter().any(|w| w == outcome) && !rules.outcome_patterns.iter().any(|p| search(p, outcome)) {
            return Some(format!("is a scan marker with an outcome outside the spec's: {}", py::repr(&head(outcome))));
        }
    }
    None
}

/// `read_document`: decode the payload, a JSON array the frame would wrap.
pub fn read_document(raw: &[u8]) -> Envelope {
    if raw.len() > MAX_DECOMPRESSED_BYTES {
        return Envelope::Malformed(format!("payload is past the {MAX_DECOMPRESSED_BYTES}-byte bound"));
    }
    let doc = match pyjson::loads(raw) {
        Ok(doc) => doc,
        Err(e) => return Envelope::Malformed(format!("payload is not valid JSON: {e}")),
    };
    let PyValue::List(items) = doc else {
        return Envelope::Malformed(format!("payload is {}, expected a JSON array", doc.type_name()));
    };
    let mut rows = Vec::with_capacity(items.len());
    let mut ignored = std::collections::HashSet::new();
    for (i, item) in items.iter().enumerate() {
        if let Some(problem) = row_problem(item) {
            return Envelope::Malformed(format!("row {i} {problem} (SPEC.md 5)"));
        }
        let PyValue::Dict(map) = item else { unreachable!("row_problem refuses a non-object") };
        ignored.extend(map.keys().filter(|k| !MEMBERS.contains(&k.as_str())).cloned());
        let get = |k: &str| match map.get(k) {
            Some(PyValue::Str(s)) => s.clone(),
            _ => String::new(),
        };
        rows.push(Row {
            kind: get("kind"),
            id: get("id"),
            ver: get("ver"),
            loc: get("loc"),
            extra: get("extra"),
            perms: get("perms"),
        });
    }
    let mut ignored: Vec<String> = ignored.iter().map(|n| head(n)).collect();
    ignored.sort();
    Envelope::Ok { rows, ignored }
}

/// The frame's version prefix: `arthur1.` then base64 of the gzipped document.
pub const FRAME_PREFIX: &str = "arthur1.";
/// What the collector writes in place of a payload too large for the carrier.
pub const OVERSIZE_PREFIX: &str = "ERROR:oversize:";
/// What the attribute script writes when the collector has never left a cache.
pub const NO_CACHE: &str = "no-cache";

/// What one device's attribute value turned out to be (`EnvelopeOutcome`, with `rows`
/// and `detail` where the engine's `Envelope` carries them).
#[derive(Debug, Clone)]
pub enum Framed {
    Ok { rows: Vec<Row>, ignored: Vec<String> },
    NeverReported,
    NoCache,
    Oversize(String),
    Malformed(String),
}

impl Framed {
    /// The outcome's value, which is also the `UnreadableReason`.
    pub fn outcome(&self) -> &'static str {
        match self {
            Framed::Ok { .. } => "ok",
            Framed::NeverReported => "never-reported",
            Framed::NoCache => "no-cache",
            Framed::Oversize(_) => "oversize",
            Framed::Malformed(_) => "malformed",
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Framed::Oversize(d) | Framed::Malformed(d) => Some(d),
            _ => None,
        }
    }
}

/// `read`: decode one device's inventory attribute value. None and blank are a device
/// whose attribute has never been populated, which is not an error.
pub fn read(value: Option<&str>) -> Framed {
    use base64::Engine;
    let Some(value) = value else { return Framed::NeverReported };
    let text = py::strip(value);
    if text.is_empty() {
        return Framed::NeverReported;
    }
    if text == NO_CACHE {
        return Framed::NoCache;
    }
    if let Some(detail) = text.strip_prefix(OVERSIZE_PREFIX) {
        return Framed::Oversize(detail.to_string());
    }
    let Some(encoded) = text.strip_prefix(FRAME_PREFIX) else {
        return Framed::Malformed(format!("value does not start with {}", py::repr(FRAME_PREFIX)));
    };
    if encoded.is_empty() {
        return Framed::Malformed("framed value carries no payload".into());
    }
    // `b64decode(validate=True)`: the alphabet and the padding are checked, stray
    // trailing bits are not.
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let blob = match engine.decode(encoded) {
        Ok(blob) => blob,
        Err(e) => return Framed::Malformed(format!("base64 did not decode: {e}")),
    };
    let raw = match gunzip_bounded(&blob) {
        Ok(raw) => raw,
        Err(e) => return Framed::Malformed(format!("gzip did not decompress: {e}")),
    };
    match read_document(&raw) {
        Envelope::Ok { rows, ignored } => Framed::Ok { rows, ignored },
        Envelope::Malformed(detail) => Framed::Malformed(detail),
    }
}

/// `_gunzip_bounded`: one gzip member, refusing anything past the bound.
fn gunzip_bounded(blob: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(blob)
        .take(MAX_DECOMPRESSED_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err(format!("payload expands past the {MAX_DECOMPRESSED_BYTES}-byte bound"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn malformed(raw: &str) -> String {
        match read_document(raw.as_bytes()) {
            Envelope::Malformed(m) => m,
            Envelope::Ok { .. } => panic!("{raw} was read"),
        }
    }

    #[test]
    fn members_are_the_schemas() {
        let mut names = RULES.members.clone();
        let mut ours: Vec<String> = MEMBERS.iter().map(|s| s.to_string()).collect();
        names.sort();
        ours.sort();
        assert_eq!(names, ours);
    }

    #[test]
    fn refusals() {
        assert_eq!(malformed("{}"), "payload is dict, expected a JSON array");
        assert_eq!(malformed("[1]"), "row 0 is int, expected an object (SPEC.md 5)");
        assert_eq!(malformed(r#"[{"kind":"app"}]"#), "row 0 is missing ['id'] (SPEC.md 5)");
        assert_eq!(
            malformed(r#"[{"kind":"app","id":"x","z":1,"b":null}]"#),
            "row 0 has non-string member(s): ['b', 'z'] (SPEC.md 5)"
        );
        assert_eq!(malformed(r#"[{"kind":"App","id":"x"}]"#), "row 0 has kind 'App', which is not a kind name (SPEC.md 5)");
        assert_eq!(
            malformed(r#"[{"kind":"scan","id":"x","ver":"1"}]"#),
            "row 0 is a scan marker missing ['extra'] (SPEC.md 5)"
        );
        assert_eq!(
            malformed(r#"[{"kind":"scan","id":"x","ver":"1.5","extra":"ok"}]"#),
            "row 0 is a scan marker whose ver '1.5' is not unix seconds (SPEC.md 5)"
        );
        assert_eq!(
            malformed(r#"[{"kind":"scan","id":"x","ver":"1","extra":"fine"}]"#),
            "row 0 is a scan marker with an outcome outside the spec's: 'fine' (SPEC.md 5)"
        );
    }

    #[test]
    fn trailing_newline_passes_a_dollar() {
        let Envelope::Ok { rows, ignored } =
            read_document(br#"[{"kind":"app\n","id":"x","extra2":"y"},{"kind":"scan","id":"s","ver":"5\n","extra":"timeout:3"}]"#)
        else {
            panic!()
        };
        assert_eq!(rows[0].kind, "app\n");
        assert_eq!(rows[1].ver, "5\n");
        assert_eq!(ignored, ["extra2"]);
    }
}
