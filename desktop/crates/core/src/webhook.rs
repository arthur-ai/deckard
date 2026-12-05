//! The webhook destination: a JSON array of events per POST, `batch_size` at a time.
//!
//! Port of `standalone/sinks/webhook.py` cut down: no retries, no 429 handling, no TLS
//! options, no per-event refusals. Redirects are refused, as the engine's are.

use std::time::Duration;

use crate::{Event, Sink, SinkError, config::Destination};

pub struct Webhook {
    agent: ureq::Agent,
    url: String,
    host: String,
    batch_size: usize,
    headers: Vec<(String, String)>,
}

impl Webhook {
    pub fn new(destination: &Destination) -> Self {
        let Destination::Webhook { url, batch_size, headers, .. } = destination;
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .new_agent();
        let host = url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
        Self {
            agent,
            url: url.clone(),
            host,
            batch_size: (*batch_size).max(1),
            headers: headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        }
    }
}

impl Sink for Webhook {
    /// Every event, or an error naming the destination by host alone.
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        for chunk in events.chunks(self.batch_size) {
            let mut request = self.agent.post(&self.url).header("Content-Type", "application/json");
            for (k, v) in &self.headers {
                request = request.header(k, v);
            }
            let body = serde_json::to_vec(chunk).map_err(|e| SinkError(e.to_string()))?;
            let response = request
                .send(&body[..])
                .map_err(|e| SinkError(format!("webhook at {} could not be reached: {e}", self.host)))?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                return Err(SinkError(format!("webhook at {} answered HTTP {status}", self.host)));
            }
        }
        Ok(())
    }
}
