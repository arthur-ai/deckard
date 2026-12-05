//! HTTP to Google's APIs, blocking, and the Python spellings Google's errors are reported
//! in (a response body is quoted as the dict `json.loads` makes of it).
//!
//! TEST HOOK. With `DECKARD_TEST_GOOGLE_ENDPOINT=http://127.0.0.1:PORT` set, a call to
//! `https://HOST/PATH` (or the metadata server) goes to `http://127.0.0.1:PORT/__host/HOST/PATH`
//! instead: the harness's fake Google, which the engine reaches through a TLS-intercepting
//! proxy at the real host names. Nothing else changes.

use std::io::Read;
use std::time::Duration;

pub const TEST_ENDPOINT_ENV_VAR: &str = "DECKARD_TEST_GOOGLE_ENDPOINT";

pub struct Response {
    pub status: u16,
    pub reason: String,
    pub body: String,
    /// The `Retry-After` header, where the answer carries one.
    pub retry_after: Option<String>,
}

pub struct Http {
    agent: ureq::Agent,
    test_endpoint: Option<String>,
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_body(Some(Duration::from_secs(60)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build()
            .into();
        Http { agent, test_endpoint: std::env::var(TEST_ENDPOINT_ENV_VAR).ok().filter(|v| !v.is_empty()) }
    }

    fn url(&self, url: &str) -> String {
        let Some(endpoint) = &self.test_endpoint else { return url.to_string() };
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
        format!("{}/__host/{rest}", endpoint.trim_end_matches('/'))
    }

    fn read(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Response, String> {
        let mut response = response.map_err(|e| e.to_string())?;
        let status = response.status();
        let retry_after = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(String::from);
        let mut body = String::new();
        response.body_mut().as_reader().read_to_string(&mut body).map_err(|e| e.to_string())?;
        Ok(Response { status: status.as_u16(), reason: status.canonical_reason().unwrap_or_default().to_string(), body, retry_after })
    }

    pub fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, String> {
        let mut request = self.agent.get(self.url(url));
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        Self::read(request.call())
    }

    pub fn post(&self, url: &str, content_type: &str, body: &str, headers: &[(&str, &str)]) -> Result<Response, String> {
        let mut request = self.agent.post(self.url(url)).header("Content-Type", content_type);
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        Self::read(request.send(body))
    }

    /// `_metadata.is_on_gce`'s ping, with a short timeout.
    pub fn metadata_reachable(&self, host: &str) -> bool {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(1)))
            .build()
            .into();
        agent
            .get(self.url(&format!("{host}/computeMetadata/v1/")))
            .header("Metadata-Flavor", "Google")
            .call()
            .is_ok_and(|r| r.headers().get("Metadata-Flavor").is_some_and(|v| v == "Google"))
    }
}

/// `urllib.parse.quote_plus`-style encoding for a query value or a form field.
pub fn encode(s: &str) -> String {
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

/// `str(value)` of a JSON value as Python holds it.
pub fn py_str(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => PyJson::repr(&other.to_string()).unwrap_or_default(),
    }
}

/// `repr(json.loads(text))`, keys in the order the text has them.
pub struct PyJson<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> PyJson<'a> {
    pub fn repr(text: &'a str) -> Option<String> {
        let mut p = PyJson { s: text.as_bytes(), i: 0 };
        let out = p.value()?;
        p.ws();
        (p.i == p.s.len()).then_some(out)
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Option<()> {
        self.ws();
        (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    fn value(&mut self) -> Option<String> {
        self.ws();
        match *self.s.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut items = Vec::new();
                if self.eat(b'}').is_none() {
                    loop {
                        self.ws();
                        let key = self.string()?;
                        self.eat(b':')?;
                        let value = self.value()?;
                        items.push(format!("{}: {value}", deckard_core::py::repr(&key)));
                        if self.eat(b',').is_none() {
                            self.eat(b'}')?;
                            break;
                        }
                    }
                }
                Some(format!("{{{}}}", items.join(", ")))
            }
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                if self.eat(b']').is_none() {
                    loop {
                        items.push(self.value()?);
                        if self.eat(b',').is_none() {
                            self.eat(b']')?;
                            break;
                        }
                    }
                }
                Some(format!("[{}]", items.join(", ")))
            }
            b'"' => Some(deckard_core::py::repr(&self.string()?)),
            b't' => self.word("true", "True"),
            b'f' => self.word("false", "False"),
            b'n' => self.word("null", "None"),
            _ => self.number(),
        }
    }

    fn word(&mut self, json: &str, py: &str) -> Option<String> {
        self.s[self.i..].starts_with(json.as_bytes()).then(|| {
            self.i += json.len();
            py.to_string()
        })
    }

    fn number(&mut self) -> Option<String> {
        let start = self.i;
        while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.i]).ok()?;
        if text.is_empty() {
            return None;
        }
        if !text.contains(['.', 'e', 'E']) {
            return text.parse::<i128>().ok().map(|n| n.to_string());
        }
        let f: f64 = text.parse().ok()?;
        Some(if f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { format!("{f}") })
    }

    fn string(&mut self) -> Option<String> {
        if self.s.get(self.i) != Some(&b'"') {
            return None;
        }
        let start = self.i;
        self.i += 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'\\' => self.i += 2,
                b'"' => {
                    self.i += 1;
                    let raw = std::str::from_utf8(&self.s[start..self.i]).ok()?;
                    return serde_json::from_str::<String>(raw).ok();
                }
                _ => self.i += 1,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_quoted_as_python_prints_the_dict() {
        let body = r#"{"error": {"code": 403, "message": "Permission 'x' denied", "status": "PERMISSION_DENIED", "details": [{"a": true, "b": null, "c": 1.5}]}}"#;
        assert_eq!(
            PyJson::repr(body).unwrap(),
            "{'error': {'code': 403, 'message': \"Permission 'x' denied\", 'status': 'PERMISSION_DENIED', 'details': \
             [{'a': True, 'b': None, 'c': 1.5}]}}"
        );
        assert!(PyJson::repr("{nope}").is_none());
        assert_eq!(encode("a b/c"), "a+b%2Fc");
    }
}
