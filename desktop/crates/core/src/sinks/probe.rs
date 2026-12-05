//! ADDED FOR THE DESKTOP APP: one request that tells whether a destination can be
//! reached with its credentials, for the Settings screen's Test button. The engine has
//! no such check. Nothing sent is an event:
//! * Elasticsearch: `GET` the cluster's root, which needs the same credentials `_bulk`
//!   does; it answers with its name and version.
//! * Splunk HEC: an empty `POST` to the configured endpoint, which checks the token
//!   before it reads the body: a good token gets `No data` (code 5), a bad one 401/403.
//! * A webhook: a `POST` of `[]`, an empty batch, with the configured headers.
//!
//! What it reports never carries the destination's secrets, nor the URL's path or query.

use serde_json::Value;

use super::{Answer, Framing, HttpSink, elasticsearch, splunk_hec, webhook};
use crate::destination::Destination;

fn get(sink: &HttpSink<impl Framing>, method: &str, url: &str, body: &[u8], headers: &[(String, String)]) -> Result<Answer, String> {
    let mut request = match method {
        "GET" => ureq::http::Request::get(url),
        _ => ureq::http::Request::post(url),
    };
    for (k, v) in headers {
        request = request.header(k, v);
    }
    let request = request.body(body.to_vec()).map_err(|e| e.to_string())?;
    match sink.agent.run(request) {
        Ok(mut r) => {
            let body = r.body_mut().with_config().limit(1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
            Ok(Answer { status: r.status().as_u16(), retry_after: None, body })
        }
        Err(ureq::Error::Timeout(_)) => Err("it did not answer in time".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Ok with what was reached, or Err with why not.
pub fn probe(destination: &Destination) -> Result<String, String> {
    match destination {
        Destination::Elasticsearch { http, api_key, username, password, .. } => {
            let framing = elasticsearch::Elasticsearch::new(api_key.as_deref(), username.as_deref(), password.as_deref(), "");
            let headers = vec![("Authorization".to_string(), framing.authorization().to_string())];
            let sink = HttpSink::new(http, framing)?;
            let url = Url::root(&http.url);
            let answer = run(&sink, "GET", &url, b"", &headers)?;
            match answer.status {
                200..=299 => {
                    let info: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
                    let version = info.pointer("/version/number").and_then(Value::as_str);
                    let name = info.get("cluster_name").and_then(Value::as_str);
                    Ok(match (name, version) {
                        (Some(n), Some(v)) => format!("Reached Elasticsearch {v}, cluster {n}, at {}.", sink.ctx.host),
                        _ => format!("Reached Elasticsearch at {}.", sink.ctx.host),
                    })
                }
                401 | 403 => Err(sink.ctx.redact(&format!(
                    "Elasticsearch at {} refused the credentials ({}): {}",
                    sink.ctx.host,
                    answer.status,
                    answer.text(200)
                ))),
                s => Err(sink.ctx.redact(&format!("Elasticsearch at {} answered {s}: {}", sink.ctx.host, answer.text(200)))),
            }
        }
        Destination::SplunkHec { http, token, index, source, sourcetype } => {
            let sink = HttpSink::new(http, splunk_hec::SplunkHec::new(token, index.as_deref(), source, sourcetype))?;
            let headers = vec![("Authorization".to_string(), format!("Splunk {token}"))];
            let answer = run(&sink, "POST", &http.url, b"", &headers)?;
            let code = serde_json::from_slice::<Value>(&answer.body).ok().and_then(|v| v.get("code").and_then(Value::as_i64));
            match (answer.status, code) {
                (200..=299, _) | (400, Some(5)) => Ok(format!("Reached Splunk HEC at {}; it accepted the token.", sink.ctx.host)),
                (401 | 403, _) => Err(sink.ctx.redact(&format!(
                    "Splunk HEC at {} refused the token ({}): {}",
                    sink.ctx.host,
                    answer.status,
                    answer.text(200)
                ))),
                (s, _) => Err(sink.ctx.redact(&format!("Splunk HEC at {} answered {s}: {}", sink.ctx.host, answer.text(200)))),
            }
        }
        Destination::Webhook { http, headers } => {
            let framing = webhook::Webhook::new(headers);
            let (body, sent) = framing.encode(&[]);
            let sink = HttpSink::new(http, framing)?;
            let answer = run(&sink, "POST", &http.url, &body, &sent)?;
            match answer.status {
                200..=299 => Ok(format!("Reached the webhook at {}; it accepted an empty batch ({}).", sink.ctx.host, answer.status)),
                s => Err(sink.ctx.redact(&format!("The webhook at {} answered {s}: {}", sink.ctx.host, answer.text(200)))),
            }
        }
        Destination::Csv { path } => super::csv::Csv::open(path).map(|_| format!("Deckard can write {}.", path.display())),
    }
}

fn run(sink: &HttpSink<impl Framing>, method: &str, url: &str, body: &[u8], headers: &[(String, String)]) -> Result<Answer, String> {
    get(sink, method, url, body, headers)
        .map_err(|e| sink.ctx.redact(&format!("Could not reach {} at {}: {e}", sink.ctx.kind, sink.ctx.host)))
}

struct Url;

impl Url {
    /// The cluster's root: the configured URL with its query dropped and one trailing `/`.
    fn root(url: &str) -> String {
        let base = url.split(['?', '#']).next().unwrap_or(url);
        format!("{}/", base.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::destination::Http;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// One connection answered with `status` and `body`; returns the base URL and what
    /// was asked.
    fn serve(status: u16, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // The head, then as much body as it says it has.
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if body.len() >= length || n == 0 {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let asked = String::from_utf8_lossy(&got).to_string();
            let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            s.write_all(reply.as_bytes()).unwrap();
            asked
        });
        (base, handle)
    }

    fn http(url: String) -> Http {
        Http { allow_insecure_http: true, ..Http::new(url) }
    }

    #[test]
    fn elasticsearch_reads_the_cluster_root_with_its_credentials() {
        let (base, asked) = serve(200, r#"{"cluster_name": "c1", "version": {"number": "8.15.0"}}"#);
        let d = Destination::Elasticsearch {
            http: http(format!("{base}/")),
            api_key: Some("id:key".into()),
            username: None,
            password: None,
            index: "x".into(),
            pipeline: None,
        };
        let ok = probe(&d).unwrap();
        assert!(ok.contains("8.15.0") && ok.contains("c1"), "{ok}");
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("GET / "), "{asked}");
        assert!(asked.contains("authorization: ApiKey aWQ6a2V5"), "{asked}");
    }

    #[test]
    fn a_refused_hec_token_is_named_but_never_shown() {
        let (base, _) = serve(403, r#"{"text": "Invalid token tok-123", "code": 4}"#);
        let d = Destination::SplunkHec {
            http: http(format!("{base}/services/collector/event")),
            token: "tok-123".into(),
            index: None,
            source: "s".into(),
            sourcetype: "t".into(),
        };
        let err = probe(&d).unwrap_err();
        assert!(err.contains("refused the token"), "{err}");
        assert!(!err.contains("tok-123"), "{err}");
    }

    #[test]
    fn a_good_hec_token_gets_no_data() {
        let (base, _) = serve(400, r#"{"text": "No data", "code": 5}"#);
        let d = Destination::SplunkHec {
            http: http(format!("{base}/services/collector/event")),
            token: "tok".into(),
            index: None,
            source: "s".into(),
            sourcetype: "t".into(),
        };
        assert!(probe(&d).unwrap().contains("accepted the token"));
    }

    #[test]
    fn a_webhook_gets_an_empty_batch_with_its_headers() {
        let (base, asked) = serve(204, "");
        let headers = [("Authorization".to_string(), "Bearer hook-secret".to_string())].into();
        let d = Destination::Webhook { http: http(format!("{base}/hook")), headers };
        probe(&d).unwrap();
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("POST /hook "), "{asked}");
        assert!(asked.ends_with("[]"), "{asked}");
    }

    #[test]
    fn an_unreachable_destination_says_so() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let d = Destination::Webhook { http: http(format!("{base}/hook")), headers: Default::default() };
        assert!(probe(&d).unwrap_err().starts_with("Could not reach webhook"));
    }
}
