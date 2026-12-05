//! Any HTTPS endpoint that takes a JSON array of events in a POST: `webhook.py`.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{Framing, py_dumps};
use crate::Event;

/// Authenticates with whatever headers the destination configures.
pub struct Webhook {
    headers: Vec<(String, String)>,
}

impl Webhook {
    pub fn new(headers: &BTreeMap<String, String>) -> Self {
        Webhook { headers: headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect() }
    }
}

impl Framing for Webhook {
    fn kind(&self) -> &'static str {
        "webhook"
    }

    fn secrets(&self) -> Vec<String> {
        self.headers.iter().map(|(_, v)| v.clone()).collect()
    }

    fn encode(&self, batch: &[&Event]) -> (Vec<u8>, Vec<(String, String)>) {
        let body = py_dumps(&Value::Array(batch.iter().map(|e| (*e).clone()).collect()));
        // `{"Content-Type": ..., **headers}`: a configured Content-Type replaces it.
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        for (k, v) in &self.headers {
            headers.retain(|(h, _)| h != k);
            headers.push((k.clone(), v.clone()));
        }
        (body.into_bytes(), headers)
    }
}
