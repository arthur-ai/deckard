//! What is compared, and what is masked because it differs from run to run.
//!
//! MASKED, keeping whether it was set: each event's `observed_at` (when the scan sent
//! it) and, on an outcome, `job_id` and `scan_id` (a random UUID per run), `started_at`,
//! `finished_at` and `output_column_check.checked_at`. Everything else is compared
//! exactly, including the source and config ids, which both mint as UUIDv5 from names.
//!
//! ORDER IS NOT COMPARED. Events are sorted by type, source and record id: the engine
//! sends them in batches as a scan goes, and only what arrived matters to a destination.

use serde_json::Value;

const MASK: &str = "<masked>";

pub fn events(mut events: Vec<Value>) -> Vec<Value> {
    for event in &mut events {
        mask(event, &["observed_at"]);
        if let Some(outcome) = event.get_mut("outcome") {
            mask(outcome, &["job_id", "scan_id", "started_at", "finished_at"]);
            if let Some(check) = outcome.get_mut("output_column_check") {
                mask(check, &["checked_at"]);
            }
        }
    }
    events.sort_by_key(key);
    events
}

fn mask(value: &mut Value, keys: &[&str]) {
    if let Some(map) = value.as_object_mut() {
        for key in keys {
            if let Some(v) = map.get_mut(*key)
                && !v.is_null()
            {
                *v = Value::String(MASK.into());
            }
        }
    }
}

fn key(event: &Value) -> (String, String, String, String) {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let record = event
        .get("agent")
        .or_else(|| event.get("mcp_server"))
        .map(|r| text(&r["external_id"]))
        .unwrap_or_default();
    (
        text(&event["event_type"]),
        text(&event["source"]["name"]),
        text(&event["source"]["config_name"]),
        record,
    )
}

/// Every object's keys in sorted order, whatever order the map type keeps.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&map[k]))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// One value on one line, keys sorted.
pub fn canonical(value: &Value) -> String {
    serde_json::to_string(&sorted(value)).unwrap()
}

/// One event per line block, keys sorted, so a diff points at the field that differs.
pub fn pretty(events: &[Value]) -> String {
    events
        .iter()
        .map(|e| serde_json::to_string_pretty(&sorted(e)).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

pub fn outcomes(events: &[Value]) -> usize {
    events.iter().filter(|e| e["event_type"] == "arthur.discovery.scan_outcome").count()
}

pub fn summary(events: &[Value]) -> String {
    let count = |t: &str| events.iter().filter(|e| e["event_type"] == t).count();
    let failed = events
        .iter()
        .filter(|e| e["outcome"]["succeeded"] == false)
        .count();
    format!(
        "{} agent, {} mcp_server, {} scan_outcome event(s) ({} failed scan(s))",
        count("arthur.discovery.agent"),
        count("arthur.discovery.mcp_server"),
        count("arthur.discovery.scan_outcome"),
        failed
    )
}
