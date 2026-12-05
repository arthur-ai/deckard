//! Where events go: every sink target the engine has. Port of engine 2.1.1161's
//! `standalone/sinks/` (`http.py`, `webhook.py`, `siem/elasticsearch.py`,
//! `siem/splunk_hec.py`, `csv_file.py`); their module docstrings are the spec.
//!
//! An HTTP target ([`HttpSink`]) sends `batch_size` events per request, never follows a
//! redirect, retries a dropped connection or a 429/5xx up to three attempts in all
//! (honouring `Retry-After`, capped at 30s, else 1s then 2s), and reads a 2xx that speaks
//! for each event (Elasticsearch's `_bulk`): an event refused for what it holds is
//! returned as a [`Refused`] and the scan goes on; one refused for now is re-sent alone.
//! Its errors never carry its secrets, nor the URL's password, path or query.
//!
//! DIFFERENCES. A body is written as Python's `json.dumps` writes it (`", "`, `": "`,
//! non-ASCII escaped), but an object's keys are in sorted order, where the engine keeps
//! the order its dicts were built in: the same JSON, keyed differently. (The app's build
//! enables serde_json's `preserve_order` through its UI crates, and so keeps insertion
//! order, as the engine does; `deckard-headless` sorts.) A connection
//! error's text is ureq's, not requests'.

pub mod csv;
pub mod elasticsearch;
pub mod probe;
pub mod splunk_hec;
pub mod tls;
pub mod webhook;

use std::time::Duration;

use serde_json::Value;

use crate::{Event, Refused, Sink, SinkError, destination::Destination, scan::redact};

const DELIVERY_ATTEMPTS: u32 = 3;
const RETRY_STATUSES: &[u16] = &[429, 500, 502, 503, 504];
const MAX_RETRY_DELAY_SECONDS: f64 = 30.0;
/// `ERROR_BODY_CHARS`.
pub const ERROR_BODY_CHARS: usize = 300;

/// The sink for a destination, as `build_sink` makes it. Fails as the engine fails at
/// startup: a csv file that cannot be written, a certificate that will not load.
pub fn build(destination: &Destination) -> Result<Box<dyn Sink>, String> {
    Ok(match destination {
        Destination::Webhook { http, headers } => Box::new(HttpSink::new(http, webhook::Webhook::new(headers))?),
        Destination::Elasticsearch { http, api_key, username, password, index, pipeline } => {
            let framing = elasticsearch::Elasticsearch::new(api_key.as_deref(), username.as_deref(), password.as_deref(), index);
            let mut sink = HttpSink::new(http, framing)?;
            sink.url = elasticsearch::bulk_url(&http.url, pipeline.as_deref());
            Box::new(sink)
        }
        Destination::SplunkHec { http, token, index, source, sourcetype } => {
            Box::new(HttpSink::new(http, splunk_hec::SplunkHec::new(token, index.as_deref(), source, sourcetype))?)
        }
        Destination::Csv { path } => Box::new(csv::Csv::open(path)?),
    })
}

/// The destination's secrets, for a caller to scrub from what it logs.
pub fn secrets(destination: &Destination) -> Vec<String> {
    match destination {
        Destination::Webhook { http, headers } => with_url(http, headers.values().cloned().collect()),
        Destination::Elasticsearch { http, api_key, username, password, .. } => with_url(
            http,
            elasticsearch::Elasticsearch::new(api_key.as_deref(), username.as_deref(), password.as_deref(), "").secrets(),
        ),
        Destination::SplunkHec { http, token, .. } => with_url(http, vec![token.clone()]),
        Destination::Csv { .. } => Vec::new(),
    }
}

fn with_url(http: &crate::destination::Http, mut secrets: Vec<String>) -> Vec<String> {
    let parts = Url::split(&http.url);
    secrets.extend([parts.password, Some(parts.path), Some(parts.query)].into_iter().flatten());
    secrets.retain(|s| !s.is_empty() && s != "/");
    secrets
}

/// What a 2xx said about each event of the request it answered, by position.
#[derive(Default)]
pub struct EventResults {
    pub refused: Vec<Refused>,
    /// Refused for now: re-sent on the next attempt.
    pub retry: Vec<Refused>,
}

/// How one HTTP target frames a batch and reads its answer.
pub trait Framing: Send {
    fn kind(&self) -> &'static str;
    /// The credentials sent with each request.
    fn secrets(&self) -> Vec<String>;
    /// The body and headers for one batch.
    fn encode(&self, batch: &[&Event]) -> (Vec<u8>, Vec<(String, String)>);
    /// What a 2xx says about each event; most mean every one was taken.
    fn read_accepted(&self, _answer: &Answer, _count: usize, _ctx: &Context) -> Result<EventResults, SinkError> {
        Ok(EventResults::default())
    }
}

/// A response, as far as a sink reads one.
pub struct Answer {
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

impl Answer {
    /// `response.text[:n]`.
    pub fn text(&self, n: usize) -> String {
        String::from_utf8_lossy(&self.body).chars().take(n).collect()
    }
}

/// What a framing needs to word an error.
pub struct Context {
    pub kind: &'static str,
    pub host: String,
    secrets: Vec<String>,
}

impl Context {
    pub fn redact(&self, text: &str) -> String {
        let secrets: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
        redact(text, &secrets)
    }
}

/// `HttpSink`.
pub struct HttpSink<F: Framing> {
    agent: ureq::Agent,
    pub(crate) url: String,
    batch_size: usize,
    framing: F,
    ctx: Context,
    sleep: fn(f64),
}

fn sleep(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds.max(0.0)));
}

/// `urlsplit`, as far as a sink reads it.
pub struct Url {
    pub hostname: Option<String>,
    pub port: Option<String>,
    pub password: Option<String>,
    pub path: String,
    pub query: String,
}

impl Url {
    pub fn split(url: &str) -> Url {
        let rest = url.split_once("://").map_or(url, |(_, r)| r);
        let rest = rest.split('#').next().unwrap_or_default();
        let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (netloc, path) = match before_query.find('/') {
            Some(i) => (&before_query[..i], &before_query[i..]),
            None => (before_query, ""),
        };
        let (userinfo, hostport) = match netloc.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, netloc),
        };
        let password = userinfo.and_then(|u| u.split_once(':')).map(|(_, p)| p.to_string());
        let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
            let (h, after) = rest.split_once(']').unwrap_or((rest, ""));
            (h.to_string(), after.strip_prefix(':').map(str::to_string))
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p.to_string())),
                None => (hostport.to_string(), None),
            }
        };
        Url {
            hostname: Some(host.to_lowercase()).filter(|h| !h.is_empty()),
            port: port.filter(|p| !p.is_empty()),
            password,
            path: path.to_string(),
            query: query.to_string(),
        }
    }
}

impl<F: Framing> HttpSink<F> {
    pub fn new(http: &crate::destination::Http, framing: F) -> Result<Self, String> {
        let agent = tls::agent(http)?;
        let parts = Url::split(&http.url);
        let mut host = parts.hostname.clone().unwrap_or_else(|| "destination".into());
        if let Some(port) = &parts.port {
            host = format!("{host}:{port}");
        }
        if http.tls_verification == crate::destination::TlsVerification::Off {
            log::warn!(
                "TLS verification is off for {} at {host}: its certificate is not checked, so the credentials and events \
                 go to whatever answers at that address. For a self-signed certificate, set ca_certificate and \
                 tls_verification: ca_only instead.",
                framing.kind()
            );
        }
        let secrets = with_url(http, framing.secrets());
        Ok(HttpSink {
            agent,
            url: http.url.clone(),
            batch_size: http.batch_size.max(1),
            ctx: Context { kind: framing.kind(), host, secrets },
            framing,
            sleep,
        })
    }

    /// One request; Err is the connection's failure, named as requests names it.
    fn post(&self, body: &[u8], headers: &[(String, String)]) -> Result<Answer, (&'static str, String)> {
        let mut request = self.agent.post(&self.url);
        for (k, v) in headers {
            request = request.header(k, v);
        }
        match request.send(body) {
            Ok(mut r) => {
                let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
                let body = r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| ("ConnectionError", e.to_string()))?;
                Ok(Answer { status: r.status().as_u16(), retry_after, body })
            }
            Err(ureq::Error::Timeout(_)) => Err(("ReadTimeout", "the destination did not answer in time".into())),
            Err(e @ (ureq::Error::Tls(_) | ureq::Error::Rustls(_))) => Err(("SSLError", e.to_string())),
            Err(ureq::Error::Io(e)) if e.to_string().contains("certificate") || e.to_string().contains("InvalidCertificate") => {
                Err(("SSLError", e.to_string()))
            }
            Err(e) => Err(("ConnectionError", e.to_string())),
        }
    }

    /// `_post`: one batch, and what it refused by position in it.
    fn post_batch(&self, batch: &[&Event]) -> Result<Vec<Refused>, SinkError> {
        let (kind, host) = (self.ctx.kind, &self.ctx.host);
        let mut pending: Vec<usize> = (0..batch.len()).collect();
        let mut refused = Vec::new();
        for attempt in 1..=DELIVERY_ATTEMPTS {
            let last = attempt == DELIVERY_ATTEMPTS;
            let sending: Vec<&Event> = pending.iter().map(|p| batch[*p]).collect();
            let (body, headers) = self.framing.encode(&sending);
            let (reason, delay) = match self.post(&body, &headers) {
                Err(("SSLError", e)) if e.contains("certificate") || e.contains("Certificate") || e.contains("UnknownIssuer") => {
                    return Err(SinkError(self.ctx.redact(&format!(
                        "{kind} at {host} presented a certificate the engine does not trust: {e}. Set ca_certificate to \
                         the CA that issued it, and tls_verification: ca_only if the certificate does not name this host."
                    ))));
                }
                Err((name, e)) => {
                    if last {
                        return Err(SinkError(
                            self.ctx.redact(&format!("Could not reach {kind} at {host} after {attempt} attempt(s): {name}: {e}")),
                        ));
                    }
                    (name.to_string(), backoff(attempt))
                }
                Ok(answer) if (200..300).contains(&answer.status) => {
                    let results = self.framing.read_accepted(&answer, sending.len(), &self.ctx)?;
                    refused.extend(results.refused.into_iter().map(|r| Refused { position: pending[r.position], ..r }));
                    let Some(first) = results.retry.first() else { return Ok(refused) };
                    if last {
                        let kept = if results.retry.len() < sending.len() { ", and kept the rest" } else { "" };
                        return Err(SinkError(self.ctx.redact(&format!(
                            "{kind} at {host} still refused {} of {} event(s) after {attempt} attempt(s){kept}: {}: {}",
                            results.retry.len(),
                            sending.len(),
                            first.reason,
                            first.detail
                        ))));
                    }
                    let reason = first.reason.clone();
                    pending = results.retry.iter().map(|r| pending[r.position]).collect();
                    (reason, backoff(attempt))
                }
                Ok(answer) if !RETRY_STATUSES.contains(&answer.status) || last => {
                    let hint = if (300..400).contains(&answer.status) {
                        " (a redirect, which is not followed: set url to the address it points at)"
                    } else {
                        ""
                    };
                    return Err(SinkError(self.ctx.redact(&format!(
                        "{kind} at {host} refused {} event(s) with HTTP {}{hint}: {}",
                        sending.len(),
                        answer.status,
                        answer.text(ERROR_BODY_CHARS)
                    ))));
                }
                Ok(answer) => {
                    // `_retry_after(...) or _backoff(...)`: a Retry-After of 0 reads as none.
                    let delay = retry_after(answer.retry_after.as_deref()).filter(|d| *d != 0.0).unwrap_or_else(|| backoff(attempt));
                    (format!("HTTP {}", answer.status), delay)
                }
            };
            log::warn!("Could not deliver {} event(s) to {kind} at {host} ({reason}); retrying in {}s", pending.len(), py_g(delay));
            (self.sleep)(delay);
        }
        unreachable!("the last attempt returns")
    }
}

/// `_backoff`.
fn backoff(attempt: u32) -> f64 {
    2f64.powi(attempt as i32 - 1)
}

/// `_retry_after`: seconds, capped; the HTTP-date form is ignored.
fn retry_after(value: Option<&str>) -> Option<f64> {
    let seconds: f64 = value?.trim().parse().ok()?;
    if seconds.is_nan() {
        return None;
    }
    Some(seconds.clamp(0.0, MAX_RETRY_DELAY_SECONDS))
}

/// `f"{x:g}"`.
fn py_g(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e6 { format!("{}", x as i64) } else { format!("{x}") }
}

impl<F: Framing> Sink for HttpSink<F> {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        self.send(events).map(|_| ())
    }

    /// `send`: every event, a batch per request, in order. A batch that cannot be
    /// delivered fails, and the batches before it stay delivered.
    fn send(&mut self, events: &[Event]) -> Result<Vec<Refused>, SinkError> {
        let mut refused = Vec::new();
        for (n, chunk) in events.chunks(self.batch_size).enumerate() {
            let start = n * self.batch_size;
            let batch: Vec<&Event> = chunk.iter().collect();
            refused.extend(self.post_batch(&batch)?.into_iter().map(|r| Refused { position: start + r.position, ..r }));
        }
        Ok(refused)
    }
}

/// `urllib.parse.quote_plus`.
pub fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `json.dumps(value)`: Python's separators, non-ASCII escaped, floats as `repr`.
pub fn py_dumps(value: &Value) -> String {
    let mut out = String::new();
    write_py(value, &mut out);
    out
}

fn write_py(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => out.push_str(&i.to_string()),
            (_, Some(u), _) => out.push_str(&u.to_string()),
            (_, _, Some(f)) => out.push_str(&py_float(f)),
            _ => out.push_str(&n.to_string()),
        },
        Value::String(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\u{08}' => out.push_str("\\b"),
                    '\u{0c}' => out.push_str("\\f"),
                    c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                        let mut buf = [0u16; 2];
                        for unit in c.encode_utf16(&mut buf) {
                            out.push_str(&format!("\\u{unit:04x}"));
                        }
                    }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_py(v, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_py(&Value::String(k.clone()), out);
                out.push_str(": ");
                write_py(v, out);
            }
            out.push('}');
        }
    }
}

/// `float.__repr__`: the shortest round-trip digits, positional from 1e-4 to 1e16.
pub fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |m| ("-", m));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    if (-4..16).contains(&exp) {
        let n = digits.len() as i32;
        if exp >= 0 {
            let int_len = exp + 1;
            if n <= int_len {
                format!("{sign}{digits}{}.0", "0".repeat((int_len - n) as usize))
            } else {
                format!("{sign}{}.{}", &digits[..int_len as usize], &digits[int_len as usize..])
            }
        } else {
            format!("{sign}0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let m = if digits.len() > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        format!("{sign}{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn floats_and_strings_are_written_as_python_writes_them() {
        for (f, s) in [(1764000000.0, "1764000000.0"), (1764000000.123456, "1764000000.123456"), (0.0001, "0.0001"), (1e-5, "1e-05"), (1e16, "1e+16"), (123.5, "123.5"), (-2.5e20, "-2.5e+20")] {
            assert_eq!(py_float(f), s);
        }
        let dumped = py_dumps(&json!({"b": [1, "é\n"], "a": null}));
        // Keys sorted, or as built where serde_json preserves order.
        assert!(
            dumped == "{\"a\": null, \"b\": [1, \"\\u00e9\\n\"]}" || dumped == "{\"b\": [1, \"\\u00e9\\n\"], \"a\": null}",
            "{dumped}"
        );
        assert_eq!(py_dumps(&json!("\u{1F600}")), "\"\\ud83d\\ude00\"");
    }

    #[test]
    fn urls_split_as_urlsplit_does() {
        let u = Url::split("https://user:pw@Example.COM:9200/base/path?a=1#f");
        assert_eq!((u.hostname.as_deref(), u.port.as_deref(), u.password.as_deref()), (Some("example.com"), Some("9200"), Some("pw")));
        assert_eq!((u.path.as_str(), u.query.as_str()), ("/base/path", "a=1"));
        assert_eq!(retry_after(Some("90")), Some(30.0));
        assert_eq!(retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")), None);
        assert_eq!(py_g(2.0), "2");
        assert_eq!(py_g(0.5), "0.5");
    }
}
