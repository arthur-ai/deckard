//! Splunk's HTTP Event Collector: `siem/splunk_hec.py`. A batch is one request of
//! concatenated event objects, each with HEC's own `time` set to when it was observed.

use chrono::DateTime;
use serde_json::{Map, Value, json};

use super::{Framing, py_dumps, py_float};
use crate::Event;

pub struct SplunkHec {
    token: String,
    metadata: Vec<(String, String)>,
}

impl SplunkHec {
    pub fn new(token: &str, index: Option<&str>, source: &str, sourcetype: &str) -> Self {
        let mut metadata = vec![("source".to_string(), source.to_string()), ("sourcetype".to_string(), sourcetype.to_string())];
        if let Some(index) = index.filter(|i| !i.is_empty()) {
            metadata.push(("index".into(), index.into()));
        }
        SplunkHec { token: token.to_string(), metadata }
    }
}

/// `datetime.fromisoformat(observed_at).timestamp()`.
fn timestamp(observed_at: &str) -> f64 {
    DateTime::parse_from_rfc3339(observed_at)
        .map(|t| t.timestamp() as f64 + f64::from(t.timestamp_subsec_micros()) / 1e6)
        .unwrap_or(0.0)
}

impl Framing for SplunkHec {
    fn kind(&self) -> &'static str {
        "Splunk HEC"
    }

    fn secrets(&self) -> Vec<String> {
        vec![self.token.clone()]
    }

    fn encode(&self, batch: &[&Event]) -> (Vec<u8>, Vec<(String, String)>) {
        let lines: Vec<String> = batch
            .iter()
            .map(|event| {
                let mut line = Map::new();
                let time = timestamp(event["observed_at"].as_str().unwrap_or_default());
                // Exactly as Python's float repr writes it.
                line.insert("time".into(), serde_json::from_str(&py_float(time)).unwrap_or(json!(time)));
                for (k, v) in &self.metadata {
                    line.insert(k.clone(), json!(v));
                }
                line.insert("event".into(), (*event).clone());
                py_dumps(&Value::Object(line))
            })
            .collect();
        (
            lines.join("\n").into_bytes(),
            vec![("Authorization".into(), format!("Splunk {}", self.token)), ("Content-Type".into(), "application/json".into())],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_is_concatenated_events_with_their_time() {
        let hec = SplunkHec::new("tok", Some("main"), "arthur-ml-engine", "arthur:discovered_agent");
        let e = json!({"observed_at": "2026-01-02T03:04:05.250000+00:00", "event_type": "x"});
        let (body, headers) = hec.encode(&[&e, &e]);
        let body = String::from_utf8(body).unwrap();
        assert_eq!(body.lines().count(), 2);
        // Keys sorted, or in the engine's order where serde_json preserves it.
        assert!(
            body.starts_with(r#"{"event": {"event_type": "x", "observed_at": "2026-01-02T03:04:05.250000+00:00"}, "index": "main", "source": "arthur-ml-engine", "sourcetype": "arthur:discovered_agent", "time": 1767323045.25}"#)
                || body.starts_with(r#"{"time": 1767323045.25, "source": "arthur-ml-engine", "sourcetype": "arthur:discovered_agent", "index": "main", "event": {"observed_at": "2026-01-02T03:04:05.250000+00:00", "event_type": "x"}}"#),
            "{body}"
        );
        assert_eq!(headers[0], ("Authorization".to_string(), "Splunk tok".to_string()));
    }
}
