//! Elasticsearch, and so Elastic Security, through `_bulk`: `siem/elasticsearch.py`.
//!
//! A document is the event plus `@timestamp`, written with `create`. A 200 is read per
//! document: refused for what it holds (a mapping, a pipeline) is a failed record and
//! the scan goes on; 429/503 is the cluster shedding load, and only those are re-sent;
//! 401/403/404 is the destination misconfigured, which fails the batch.

use base64::Engine;
use serde_json::{Map, Value, json};

use super::{Answer, Context, ERROR_BODY_CHARS, EventResults, Framing, Url, py_dumps};
use crate::{Event, Refused, SinkError};

const BULK_FILTER_PATH: &str = "errors,items.*.status,items.*.error";
const ITEM_RETRY_STATUSES: &[i64] = &[429, 503];
const ITEM_DESTINATION_STATUSES: &[i64] = &[401, 403, 404];

pub struct Elasticsearch {
    authorization: String,
    credentials: Vec<String>,
    index: String,
    action: String,
}

impl Elasticsearch {
    pub fn new(api_key: Option<&str>, username: Option<&str>, password: Option<&str>, index: &str) -> Self {
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let (authorization, credentials) = match api_key.filter(|k| !k.is_empty()) {
            Some(key) => {
                // `id:api_key` is encoded; base64 never contains a colon.
                let credential = if key.contains(':') { b64(key) } else { key.to_string() };
                (format!("ApiKey {credential}"), vec![key.to_string(), credential])
            }
            None => {
                let password = password.unwrap_or_default();
                let credential = b64(&format!("{}:{password}", username.unwrap_or_default()));
                (format!("Basic {credential}"), vec![password.to_string(), credential])
            }
        };
        Elasticsearch { authorization, credentials, index: index.to_string(), action: py_dumps(&json!({"create": {"_index": index}})) }
    }

    /// The `Authorization` header it sends.
    pub fn authorization(&self) -> &str {
        &self.authorization
    }
}

/// `_bulk_url`: the cluster's `_bulk`, with the query the answer is read by, appended to
/// the configured query rather than re-encoding it.
pub fn bulk_url(url: &str, pipeline: Option<&str>) -> String {
    let (base, fragment) = url.split_once('#').map_or((url, None), |(b, f)| (b, Some(f)));
    let (before, query) = base.split_once('?').unwrap_or((base, ""));
    let parts = Url::split(url);
    let scheme_netloc = &before[..before.len() - parts.path.len()];
    let mut path = parts.path.trim_end_matches('/').to_string();
    if !path.ends_with("/_bulk") {
        path.push_str("/_bulk");
    }
    let enc = super::quote_plus;
    let mut extra = vec![format!("filter_path={}", enc(BULK_FILTER_PATH))];
    if let Some(p) = pipeline.filter(|p| !p.is_empty()) {
        extra.push(format!("pipeline={}", enc(p)));
    }
    let query: Vec<String> = [query.to_string(), extra.join("&")].into_iter().filter(|q| !q.is_empty()).collect();
    let mut out = format!("{scheme_netloc}{path}?{}", query.join("&"));
    if let Some(f) = fragment.filter(|f| !f.is_empty()) {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// `str(value)` of a JSON value.
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `_bulk_results`: each document's result in order, or None for a body that is not a
/// bulk response for `count` documents.
fn bulk_results(body: &[u8], count: usize) -> Option<Vec<Map<String, Value>>> {
    let body: Value = serde_json::from_slice(body).ok()?;
    let items = body.get("items")?.as_array()?;
    if items.len() != count {
        return None;
    }
    items
        .iter()
        .map(|item| {
            let item = item.as_object().filter(|i| i.len() == 1)?;
            let result = item.values().next()?.as_object()?;
            result.get("status").filter(|s| s.is_i64() || s.is_boolean())?;
            Some(result.clone())
        })
        .collect()
}

impl Framing for Elasticsearch {
    fn kind(&self) -> &'static str {
        "Elasticsearch"
    }

    fn secrets(&self) -> Vec<String> {
        self.credentials.clone()
    }

    fn encode(&self, batch: &[&Event]) -> (Vec<u8>, Vec<(String, String)>) {
        let mut lines = Vec::new();
        for event in batch {
            lines.push(self.action.clone());
            let mut doc = Map::new();
            doc.insert("@timestamp".into(), event["observed_at"].clone());
            if let Some(o) = event.as_object() {
                for (k, v) in o {
                    doc.insert(k.clone(), v.clone());
                }
            }
            lines.push(py_dumps(&Value::Object(doc)));
        }
        (
            (lines.join("\n") + "\n").into_bytes(),
            vec![("Authorization".into(), self.authorization.clone()), ("Content-Type".into(), "application/x-ndjson".into())],
        )
    }

    fn read_accepted(&self, answer: &Answer, count: usize, ctx: &Context) -> Result<EventResults, SinkError> {
        let Some(results) = bulk_results(&answer.body, count) else {
            return Err(SinkError(ctx.redact(&format!(
                "{} at {} answered HTTP {} with something other than a bulk response for {count} event(s): {}",
                ctx.kind,
                ctx.host,
                answer.status,
                answer.text(ERROR_BODY_CHARS)
            ))));
        };
        let mut out = EventResults::default();
        for (position, result) in results.iter().enumerate() {
            let status = match &result["status"] {
                Value::Bool(b) => i64::from(*b),
                s => s.as_i64().unwrap_or_default(),
            };
            let error = result.get("error").filter(|e| super::truthy(e));
            if (200..300).contains(&status) && error.is_none() {
                continue;
            }
            let (reason, detail) = match error {
                Some(Value::Object(e)) => (
                    e.get("type").filter(|t| super::truthy(t)).map(py_str).unwrap_or_else(|| format!("http_{status}")),
                    e.get("reason").filter(|r| super::truthy(r)).map(py_str).unwrap_or_default(),
                ),
                other => (format!("http_{status}"), other.map(py_str).unwrap_or_default()),
            };
            // Scrubbed before it is cut, so no part of a secret is left behind.
            let detail: String = ctx.redact(&detail).chars().take(ERROR_BODY_CHARS).collect();
            if ITEM_DESTINATION_STATUSES.contains(&status) {
                return Err(SinkError(format!(
                    "{} at {} refused writing to index {} with HTTP {status}: {reason}: {detail}",
                    ctx.kind,
                    ctx.host,
                    crate::py::repr(&self.index)
                )));
            }
            let refusal = Refused { position, reason, detail };
            if ITEM_RETRY_STATUSES.contains(&status) { out.retry.push(refusal) } else { out.refused.push(refusal) }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bulk_url_keeps_the_configured_query() {
        assert_eq!(bulk_url("https://es:9200", None), "https://es:9200/_bulk?filter_path=errors%2Citems.%2A.status%2Citems.%2A.error");
        assert_eq!(
            bulk_url("https://es:9200/gw/_bulk/?x=1", Some("ecs map")),
            "https://es:9200/gw/_bulk?x=1&filter_path=errors%2Citems.%2A.status%2Citems.%2A.error&pipeline=ecs+map"
        );
    }

    #[test]
    fn keys_are_encoded_and_documents_framed() {
        let es = Elasticsearch::new(Some("id:secret"), None, None, "logs-x");
        assert_eq!(es.authorization, format!("ApiKey {}", base64::engine::general_purpose::STANDARD.encode("id:secret")));
        let e = json!({"observed_at": "t", "event_type": "a"});
        let (body, _) = es.encode(&[&e]);
        // Keys sorted, or in insertion order where a build enables serde_json's
        // preserve_order (the app's does, through its UI crates).
        let body = String::from_utf8(body).unwrap();
        assert!(
            [
                "{\"create\": {\"_index\": \"logs-x\"}}\n{\"@timestamp\": \"t\", \"event_type\": \"a\", \"observed_at\": \"t\"}\n",
                "{\"create\": {\"_index\": \"logs-x\"}}\n{\"@timestamp\": \"t\", \"observed_at\": \"t\", \"event_type\": \"a\"}\n",
            ]
            .contains(&body.as_str()),
            "{body}"
        );
    }

    #[test]
    fn a_bulk_answer_is_read_per_document() {
        let es = Elasticsearch::new(Some("k3y-secret"), None, None, "logs-x");
        let ctx = Context { kind: "Elasticsearch", host: "es".into(), secrets: vec!["k3y-secret".into()] };
        let body = json!({"errors": true, "items": [
            {"create": {"status": 201}},
            {"create": {"status": 400, "error": {"type": "mapper_parsing_exception", "reason": "bad k3y-secret field"}}},
            {"create": {"status": 429, "error": {"type": "es_rejected_execution_exception", "reason": "queue full"}}},
        ]});
        let answer = Answer { status: 200, retry_after: None, body: body.to_string().into_bytes() };
        let r = es.read_accepted(&answer, 3, &ctx).unwrap();
        assert_eq!(r.refused, [Refused { position: 1, reason: "mapper_parsing_exception".into(), detail: "bad [redacted] field".into() }]);
        assert_eq!(r.retry[0].position, 2);
        assert!(es.read_accepted(&answer, 2, &ctx).is_err());
        let denied = json!({"items": [{"create": {"status": 403, "error": {"type": "security_exception", "reason": "no"}}}]});
        let answer = Answer { status: 200, retry_after: None, body: denied.to_string().into_bytes() };
        assert_eq!(
            es.read_accepted(&answer, 1, &ctx).err().unwrap().0,
            "Elasticsearch at es refused writing to index 'logs-x' with HTTP 403: security_exception: no"
        );
    }
}
