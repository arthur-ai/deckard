//! ai-detection-spec's conformance vectors through this matcher, held to the same
//! expectations the engine's `tests/unit/discovery/test_conformance.py` holds its own
//! to; and the vendored files held to their checksums.

use std::collections::BTreeMap;

use deckard_classify::{Matcher, Row, VECTORS_JSON};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn row(v: &Value) -> Row {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Row { kind: s("kind"), id: s("id"), ver: s("ver"), loc: s("loc"), extra: s("extra"), perms: s("perms") }
}

#[test]
fn every_vector_gives_its_result() {
    let doc: Value = serde_json::from_str(VECTORS_JSON).unwrap();
    let vectors = doc["vectors"].as_array().unwrap();
    assert!(vectors.len() >= 18);
    for vector in vectors {
        let id = vector["id"].as_str().unwrap();
        let expect = &vector["expect"];
        let catalog = serde_json::to_string(&vector["catalog"]).unwrap();
        // Re-serialized, so its routes come back sorted by name: no vector depends on
        // their order. Order-dependent behaviour is covered by the harness.
        let matcher = Matcher::from_source(Some(&catalog));
        if let Some(error) = expect.get("error").and_then(Value::as_str) {
            let err = matcher.err().unwrap_or_else(|| panic!("{id}: expected a refusal naming {error:?}"));
            assert!(err.message.contains(error), "{id}: {:?} does not name {error:?}", err.message);
            continue;
        }
        let matcher = matcher.unwrap_or_else(|e| panic!("{id}: refused: {e}"));
        let rows: Vec<Row> = vector["rows"].as_array().unwrap().iter().map(row).collect();
        let result = matcher.match_rows(&rows);

        let mut matches = vec![Value::Null; rows.len()];
        let mut findings = BTreeMap::new();
        for f in &result.findings {
            for &i in &f.evidence_rows {
                matches[i] = json!(f.agent_id);
            }
            findings.insert(
                f.agent_id.clone(),
                json!({
                    "evidence": f.evidence_rows,
                    "running": f.running,
                    "superseded": f.superseded,
                    "only_superseded": f.only_superseded,
                }),
            );
        }
        assert_eq!(Value::Array(matches.clone()), expect["matches"], "{id}: matches");
        let expected: BTreeMap<String, Value> = expect["findings"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(a, f)| {
                (a.clone(), json!({
                    "evidence": f["evidence"],
                    "running": f.get("running").cloned().unwrap_or(json!(false)),
                    "superseded": f.get("superseded").cloned().unwrap_or(json!([])),
                    "only_superseded": f.get("only_superseded").cloned().unwrap_or(json!(false)),
                }))
            })
            .collect();
        assert_eq!(findings, expected, "{id}: findings");

        let unmatched = expect["unmatched"].as_array().unwrap();
        let dropped = expect["dropped"].as_array().unwrap();
        assert_eq!(result.unmatched, unmatched.len(), "{id}: unmatched");
        assert_eq!(result.dropped, dropped.len(), "{id}: dropped");
        let neither: Vec<u64> = (0..rows.len())
            .filter(|&i| matches[i].is_null() && rows[i].kind != "scan")
            .map(|i| i as u64)
            .collect();
        let mut listed: Vec<u64> = unmatched.iter().chain(dropped).map(|v| v.as_u64().unwrap()).collect();
        listed.sort();
        assert_eq!(neither, listed, "{id}: unmatched and dropped rows");

        for (group, got) in [("scans", &result.scan_rows), ("absences", &result.absence_rows), ("gaps", &result.gap_rows)] {
            if let Some(want) = expect.get(group) {
                let mut got = got.clone();
                got.sort();
                assert_eq!(json!(got), *want, "{id}: {group}");
            }
        }
    }
}

#[test]
fn the_vendored_files_match_their_checksums() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor");
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let mut checked = 0;
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (want, name) = line.split_once("  ").unwrap();
        let bytes = std::fs::read(dir.join(name)).unwrap_or_else(|_| panic!("{name} is missing"));
        let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, want, "{name}");
        checked += 1;
    }
    assert_eq!(checked, 6);
}

#[test]
fn the_vendored_catalog_loads() {
    let m = Matcher::from_source(None).unwrap();
    assert!(m.agent_count() > 50);
    assert_eq!(m.catalog_sha(), "21b2bc9e1910");
}
