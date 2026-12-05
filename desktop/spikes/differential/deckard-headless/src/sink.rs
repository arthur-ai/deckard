//! The webhook destination: a JSON array of events per POST, `batch_size` at a time.
//!
//! Port of `standalone/sinks/webhook.py` cut to the spike: no retries, no 429 handling,
//! no TLS options, no per-event refusals. Redirects are refused, as the engine's are.

use serde_json::Value;

use crate::config::Destination;

pub struct Sink {
    client: reqwest::Client,
    url: String,
    batch_size: usize,
    headers: Vec<(String, String)>,
}

impl Sink {
    pub fn new(destination: &Destination) -> anyhow::Result<Self> {
        let Destination::Webhook { url, batch_size, headers, .. } = destination;
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(30))
                .build()?,
            url: url.clone(),
            batch_size: *batch_size,
            headers: headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        })
    }

    /// Every event, or an error naming the destination by host alone.
    pub async fn send(&self, events: &[Value]) -> Result<(), String> {
        let host = self.url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("");
        for chunk in events.chunks(self.batch_size) {
            let mut request = self.client.post(&self.url).json(chunk);
            for (k, v) in &self.headers {
                request = request.header(k, v);
            }
            let response = request
                .send()
                .await
                .map_err(|e| format!("webhook at {host} could not be reached: {}", e.without_url()))?;
            if !response.status().is_success() {
                return Err(format!("webhook at {host} answered {}", response.status().as_u16()));
            }
        }
        Ok(())
    }
}
