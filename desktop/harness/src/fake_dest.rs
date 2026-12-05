//! Receivers for every HTTP destination type, so the engine and the port can be pointed
//! at the same ones and what each sends diffed: a webhook, an Elasticsearch `_bulk`
//! endpoint and a Splunk HEC endpoint.
//!
//! ADDRESSED under the scan's own receiver path, `/__events/<phase>/<kind>/...` (`hook`,
//! `es`, `hec`), so a `dest-*` scenario's config names `${DECKARD_WEBHOOK_URL}/es` and each
//! side's requests stay apart.
//!
//! EVENTS TAKEN are added to the phase's events, as the plain receiver adds them, so the
//! usual diff compares them and the harness waits on their outcomes. A document Elastic
//! refuses, a request answered 429/5xx or refused, is not taken.
//!
//! RECORDED for the diff, per request in arrival order: its method, path and query, its
//! headers but those that differ by client or by run (`user-agent`, `accept`,
//! `accept-encoding`, `connection`, `host`, `content-length`), how many events it held, and
//! the answer given. Bodies are compared as their events, masked as `normalize` masks
//! them (and HEC's `time` and the document's `@timestamp`, the same instant), sorted
//! within the request, so key order and whitespace are not compared: they are listed
//! apart as `framing` (separators, a trailing newline, ASCII escaping).
//!
//! WHAT EACH ANSWERS, the same for both sides, decided by content and by how many
//! requests the phase has made, never by timing:
//! * `hook`: the first request 429 with `Retry-After: 1`, the second 503, then 200. A
//!   request holding an agent of source `refused-everything` is refused 500, always.
//! * `es`: the first request 503; then per document `200`, except that an agent whose
//!   `external_id` hashes to 0 mod 4 is refused `mapper_parsing_exception` (400) every
//!   time and one hashing to 1 is refused 429 the first time it is seen.
//! * `hec`: the first request 503; then `{"text": "Success", "code": 0}`; a token other
//!   than the configured one is refused 403 `Invalid token`.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use crate::fake_aws::State;
use crate::normalize;

pub const HEC_TOKEN: &str = "hec-harness-token";

/// `(phase, kind, rest)` when a request is for a destination receiver.
pub fn dest_request(path: &str) -> Option<(String, String, String)> {
    let rest = path.strip_prefix("/__events/")?;
    let mut parts = rest.splitn(3, '/');
    let phase = parts.next()?.to_string();
    let kind = parts.next()?.to_string();
    let rest = format!("/{}", parts.next().unwrap_or_default());
    ["hook", "es", "hec"].contains(&kind.as_str()).then_some((phase, kind, rest))
}

#[derive(Default)]
struct Seen {
    requests: HashMap<String, usize>,
    retried: BTreeSet<String>,
}

fn seen() -> &'static Mutex<Seen> {
    static SEEN: std::sync::OnceLock<Mutex<Seen>> = std::sync::OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(Seen::default()))
}

fn hash(s: &str) -> u32 {
    s.bytes().fold(2166136261u32, |h, b| (h ^ u32::from(b)).wrapping_mul(16777619))
}

/// What a body looks like apart from its JSON: separators, trailing newline, escaping.
fn framing(body: &str) -> String {
    format!(
        "framing: separators={} trailing-newline={} ascii-only={}",
        if body.contains("\": ") || body.contains("\", \"") { "python" } else { "compact" },
        body.ends_with('\n'),
        body.is_ascii()
    )
}

pub async fn handle(state: State, method: Method, phase: String, kind: String, rest: String, query: String, headers: HeaderMap, body: Bytes) -> Response {
    let n = {
        let mut seen = seen().lock().unwrap();
        let n = seen.requests.entry(format!("{phase}/{kind}")).or_insert(0);
        *n += 1;
        *n
    };
    let text = String::from_utf8_lossy(&body).to_string();
    let mut shown: Vec<String> = headers
        .iter()
        .filter(|(k, _)| !["user-agent", "accept", "accept-encoding", "connection", "host", "content-length"].contains(&k.as_str()))
        .map(|(k, v)| format!("{k}: {}", v.to_str().unwrap_or("?")))
        .collect();
    shown.sort();

    // The events, and anything framing them.
    let (events, framing_lines): (Vec<Value>, Vec<Value>) = match kind.as_str() {
        "hook" => (serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default(), Vec::new()),
        "es" => {
            let lines: Vec<Value> = text.lines().filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l).unwrap_or(Value::Null)).collect();
            let mut events = Vec::new();
            let mut actions = Vec::new();
            for pair in lines.chunks(2) {
                actions.push(pair[0].clone());
                let mut doc = pair.get(1).cloned().unwrap_or(Value::Null);
                let same = doc.get("@timestamp") == doc.get("observed_at");
                if let Some(o) = doc.as_object_mut() {
                    o.remove("@timestamp");
                }
                events.push(doc);
                actions.push(json!({"@timestamp is observed_at": same}));
            }
            (events, actions)
        }
        _ => {
            let mut events = Vec::new();
            let mut meta = Vec::new();
            for line in text.split('\n').filter(|l| !l.is_empty()) {
                let mut v: Value = serde_json::from_str(line).unwrap_or(Value::Null);
                let event = v.get("event").cloned().unwrap_or(Value::Null);
                let observed = event["observed_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
                let time_ok = match (v["time"].as_f64(), observed) {
                    (Some(t), Some(o)) => ((o.timestamp_micros() as f64 / 1e6) - t).abs() < 1e-5,
                    _ => false,
                };
                if let Some(o) = v.as_object_mut() {
                    o.remove("event");
                    o.insert("time".into(), json!(if time_ok { "<observed_at>" } else { "<wrong>" }));
                }
                meta.push(v);
                events.push(event);
            }
            (events, meta)
        }
    };

    // The answer, and which events it takes.
    let agent_source = |e: &Value| (e["event_type"] == "arthur.discovery.agent").then(|| e["source"]["name"].as_str().unwrap_or_default().to_string());
    let (status, answer, retry_after, taken): (u16, Value, Option<&str>, Vec<Value>) = match kind.as_str() {
        "hook" if events.iter().any(|e| agent_source(e).as_deref() == Some("refused-everything")) => {
            (500, json!({"error": "this receiver refuses refused-everything"}), None, vec![])
        }
        "hook" if n == 1 => (429, json!({"error": "slow down"}), Some("1"), vec![]),
        "hook" if n == 2 => (503, json!({"error": "busy"}), None, vec![]),
        "hook" => (200, json!({"ok": true}), None, events.clone()),
        "hec" if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some(&format!("Splunk {HEC_TOKEN}")) => {
            (403, json!({"text": "Invalid token", "code": 4}), None, vec![])
        }
        "hec" if n == 1 => (503, json!({"text": "Server is busy", "code": 9}), None, vec![]),
        "hec" => (200, json!({"text": "Success", "code": 0}), None, events.clone()),
        _ if n == 1 => (503, json!({"error": "cluster busy"}), None, vec![]),
        _ => {
            let mut items = Vec::new();
            let mut taken = Vec::new();
            let mut seen = seen().lock().unwrap();
            for e in &events {
                let id = e["agent"]["external_id"].as_str().map(str::to_string);
                let verdict = match id.as_deref().map(hash).map(|h| h % 4) {
                    Some(0) => json!({"status": 400, "error": {"type": "mapper_parsing_exception", "reason": "failed to parse field [agent.name] of type [long]"}}),
                    Some(1) if seen.retried.insert(format!("{phase}/{}", id.clone().unwrap_or_default())) => {
                        json!({"status": 429, "error": {"type": "es_rejected_execution_exception", "reason": "rejected execution: queue capacity reached"}})
                    }
                    _ => {
                        taken.push(e.clone());
                        json!({"status": 201})
                    }
                };
                items.push(json!({"create": verdict}));
            }
            (200, json!({"errors": items.iter().any(|i| i["create"]["status"] != 201), "items": items}), None, taken)
        }
    };

    let mut lines = vec![format!(
        "dest {kind} #{n} {method} {rest}{} events={} answered={status}",
        if query.is_empty() { String::new() } else { format!("?{query}") },
        events.len()
    )];
    lines.extend(shown.iter().map(|h| format!("  header {h}")));
    lines.push(format!("  {}", framing(&text)));
    for f in &framing_lines {
        lines.push(format!("  frame {}", normalize::canonical(f)));
    }
    for e in normalize::events(events.clone()) {
        lines.push(format!("  event {}", normalize::canonical(&e)));
    }
    {
        let mut recorded = state.recorded.lock().unwrap();
        // One entry per request, so sorting the calls keeps each request together.
        recorded.calls.entry(phase.clone()).or_default().push(lines.join("\n"));
        recorded.events.entry(phase).or_default().extend(taken);
    }
    let mut response = (StatusCode::from_u16(status).unwrap(), [(header::CONTENT_TYPE, "application/json")], answer.to_string()).into_response();
    if let Some(r) = retry_after {
        response.headers_mut().insert(header::RETRY_AFTER, r.parse().unwrap());
    }
    response
}
