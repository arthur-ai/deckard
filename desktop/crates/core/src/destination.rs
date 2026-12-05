//! The config's `destination`: every sink target the engine accepts, validated as its
//! pydantic models validate them. Port of engine 2.1.1161's `standalone/sinks/__init__.py`
//! (`Destination`, discriminated by `type`), `http.py` (`HttpDestination`), `webhook.py`,
//! `siem/elasticsearch.py`, `siem/splunk_hec.py` and `csv_file.py`'s config models.
//!
//! A problem is named by where it is (`destination.webhook.url`), never by what was there.
//! The wording follows pydantic's; its exact text for a wrong type is approximated.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_yaml_ng::{Mapping, Value};

/// `TLSVerification`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TlsVerification {
    /// Issuer and hostname, against the system CAs plus `ca_certificate`.
    #[default]
    Full,
    /// Issuer only, against `ca_certificate` alone.
    CaOnly,
    /// No check.
    Off,
}

impl TlsVerification {
    pub fn as_str(self) -> &'static str {
        match self {
            TlsVerification::Full => "full",
            TlsVerification::CaOnly => "ca_only",
            TlsVerification::Off => "off",
        }
    }
}

/// `HttpDestination`: what every HTTP target has.
#[derive(Clone, Debug, PartialEq)]
pub struct Http {
    pub url: String,
    pub tls_verification: TlsVerification,
    pub ca_certificate: Option<String>,
    pub allow_insecure_http: bool,
    pub batch_size: usize,
    pub timeout_seconds: f64,
}

impl Http {
    pub fn new(url: impl Into<String>) -> Self {
        Http {
            url: url.into(),
            tls_verification: TlsVerification::Full,
            ca_certificate: None,
            allow_insecure_http: false,
            batch_size: 100,
            timeout_seconds: 30.0,
        }
    }
}

/// `elasticsearch.DEFAULT_INDEX`.
pub const DEFAULT_INDEX: &str = "logs-arthur.discovery-default";
/// `SplunkHecDestination`'s defaults.
pub const DEFAULT_HEC_SOURCE: &str = "arthur-ml-engine";
pub const DEFAULT_HEC_SOURCETYPE: &str = "arthur:discovered_agent";
const INDEX_FORBIDDEN: &str = "\\/*?\"<>| ,#:";

/// Where a scan's events go.
#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
    Webhook {
        http: Http,
        /// Secrets: the one header almost every webhook needs is Authorization.
        headers: BTreeMap<String, String>,
    },
    /// Elasticsearch, and so Elastic Security, through `_bulk`.
    Elasticsearch {
        http: Http,
        api_key: Option<String>,
        username: Option<String>,
        password: Option<String>,
        index: String,
        pipeline: Option<String>,
    },
    SplunkHec {
        http: Http,
        token: String,
        index: Option<String>,
        source: String,
        sourcetype: String,
    },
    /// A CSV file on this machine, appended to.
    Csv { path: PathBuf },
}

impl Destination {
    /// The `type` it is written with.
    pub fn type_name(&self) -> &'static str {
        match self {
            Destination::Webhook { .. } => "webhook",
            Destination::Elasticsearch { .. } => "elasticsearch",
            Destination::SplunkHec { .. } => "splunk_hec",
            Destination::Csv { .. } => "csv",
        }
    }

    pub fn http(&self) -> Option<&Http> {
        match self {
            Destination::Webhook { http, .. } | Destination::Elasticsearch { http, .. } | Destination::SplunkHec { http, .. } => {
                Some(http)
            }
            Destination::Csv { .. } => None,
        }
    }

    /// A relative csv path, taken from the config file's directory.
    pub fn resolved(self, base: &Path) -> Self {
        match self {
            Destination::Csv { path } if !path.is_absolute() => Destination::Csv { path: base.join(path) },
            other => other,
        }
    }
}

/// Read and validate `destination`, pushing one line per problem.
pub fn parse(value: &Value, problems: &mut Vec<String>) -> Option<Destination> {
    let Some(map) = value.as_mapping() else {
        problems.push("  destination: Input should be a valid dictionary or object to extract fields from".into());
        return None;
    };
    let kind = match map.get("type") {
        Some(Value::String(t)) => t.as_str(),
        _ => {
            problems.push("  destination: Unable to extract tag using discriminator 'type'".into());
            return None;
        }
    };
    let mut p = Fields { map, at: format!("destination.{kind}"), problems, failed: false };
    match kind {
        "webhook" => {
            p.allow(&["type", "headers"], HTTP_KEYS);
            let http = p.http();
            let headers = p.headers();
            let http = p.checked(http)?;
            (!p.failed).then_some(Destination::Webhook { http, headers: headers? })
        }
        "elasticsearch" => {
            p.allow(&["type", "api_key", "username", "password", "index", "pipeline"], HTTP_KEYS);
            let http = p.http();
            let api_key = p.optional_string("api_key");
            let username = p.optional_string("username");
            let password = p.optional_string("password");
            let index = p.optional_string("index").unwrap_or_else(|| DEFAULT_INDEX.into());
            if !p.has_error("index") && !valid_index(&index) {
                p.problem(
                    "index",
                    &format!(
                        "Value error, must be lowercase, must not be . or .., must not start with -, _ or +, and must not \
                         contain any of {}",
                        crate::py::repr(&sorted_chars(INDEX_FORBIDDEN))
                    ),
                );
            }
            let pipeline = p.optional_string("pipeline");
            let http = p.checked(http)?;
            if p.failed {
                return None;
            }
            let basic = username.is_some() || password.is_some();
            let has_key = api_key.as_deref().is_some_and(|k| !k.is_empty());
            if has_key && basic {
                p.model_problem("Value error, set api_key, or username and password, not both");
                return None;
            }
            let both = username.as_deref().is_some_and(|u| !u.is_empty()) && password.as_deref().is_some_and(|p| !p.is_empty());
            if !has_key && !both {
                p.model_problem("Value error, set api_key, or both username and password");
                return None;
            }
            Some(Destination::Elasticsearch { http, api_key, username, password, index, pipeline })
        }
        "splunk_hec" => {
            p.allow(&["type", "token", "index", "source", "sourcetype"], HTTP_KEYS);
            let http = p.http();
            let token = p.required_string("token");
            let index = p.optional_string("index");
            let source = p.optional_string("source").unwrap_or_else(|| DEFAULT_HEC_SOURCE.into());
            let sourcetype = p.optional_string("sourcetype").unwrap_or_else(|| DEFAULT_HEC_SOURCETYPE.into());
            let http = p.checked(http)?;
            let token = token?;
            (!p.failed).then_some(Destination::SplunkHec { http, token, index, source, sourcetype })
        }
        "csv" => {
            p.allow(&["type", "path"], &[]);
            let path = p.required_string("path")?;
            if path.trim().is_empty() {
                p.problem("path", "Value error, must not be empty");
                return None;
            }
            (!p.failed).then_some(Destination::Csv { path: PathBuf::from(path) })
        }
        other => {
            p.problems.push(format!(
                "  destination: Input tag {} found using 'type' does not match any of the expected tags: 'csv', \
                 'elasticsearch', 'splunk_hec', 'webhook'",
                crate::py::repr(other)
            ));
            None
        }
    }
}

const HTTP_KEYS: &[&str] = &["url", "tls_verification", "ca_certificate", "allow_insecure_http", "batch_size", "timeout_seconds"];

fn sorted_chars(s: &str) -> String {
    let mut c: Vec<char> = s.chars().collect();
    c.sort();
    c.into_iter().collect()
}

/// `ElasticsearchDestination._index_name`.
pub fn valid_index(value: &str) -> bool {
    !(["", ".", ".."].contains(&value)
        || value != value.to_lowercase()
        || value.starts_with(['-', '_', '+'])
        || value.chars().any(|c| INDEX_FORBIDDEN.contains(c)))
}

/// `require_url`: Ok, or the problem.
pub fn require_url(url: &str, allow_http: bool) -> Result<(), String> {
    let (scheme, rest) = url.split_once("://").unwrap_or((url, ""));
    let scheme = if url.contains("://") { scheme } else { "" };
    if rest.split('/').next().unwrap_or_default().is_empty() {
        return Err("expected an absolute URL, e.g. https://host/path".into());
    }
    let scheme_l = scheme.to_lowercase();
    if scheme_l == "https" || (allow_http && scheme_l == "http") {
        return Ok(());
    }
    Err(format!(
        "must be https, got {}{}",
        if scheme.is_empty() { "no scheme" } else { scheme },
        if allow_http { "" } else { "; set allow_insecure_http to send over http" }
    ))
}

/// One destination mapping being read.
struct Fields<'a> {
    map: &'a Mapping,
    at: String,
    problems: &'a mut Vec<String>,
    failed: bool,
}

impl Fields<'_> {
    fn problem(&mut self, key: &str, message: &str) {
        self.failed = true;
        self.problems.push(format!("  {}.{key}: {message}", self.at));
    }

    fn model_problem(&mut self, message: &str) {
        self.failed = true;
        self.problems.push(format!("  {}: {message}", self.at));
    }

    fn has_error(&self, key: &str) -> bool {
        let prefix = format!("  {}.{key}:", self.at);
        self.problems.iter().any(|p| p.starts_with(&prefix))
    }

    /// `extra="forbid"`.
    fn allow(&mut self, own: &[&str], http: &[&str]) {
        let extra: Vec<String> = self
            .map
            .keys()
            .map(|k| k.as_str().map(str::to_string).unwrap_or_else(|| "?".into()))
            .filter(|k| !own.contains(&k.as_str()) && !http.contains(&k.as_str()))
            .collect();
        for k in extra {
            self.problem(&k, "Extra inputs are not permitted");
        }
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key).filter(|v| !v.is_null() || key == "tls_verification")
    }

    fn optional_string(&mut self, key: &str) -> Option<String> {
        match self.map.get(key)? {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            _ => {
                self.problem(key, "Input should be a valid string");
                None
            }
        }
    }

    fn required_string(&mut self, key: &str) -> Option<String> {
        match self.map.get(key) {
            None => {
                self.problem(key, "Field required");
                None
            }
            Some(_) => {
                let v = self.optional_string(key);
                if v.is_none() && !self.has_error(key) {
                    self.problem(key, "Input should be a valid string");
                }
                v
            }
        }
    }

    fn boolean(&mut self, key: &str, default: bool) -> bool {
        match self.get(key) {
            None => default,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) if n.as_i64() == Some(0) || n.as_i64() == Some(1) => n.as_i64() == Some(1),
            Some(Value::String(s)) => match s.to_lowercase().as_str() {
                "true" | "yes" | "on" | "1" | "t" | "y" => true,
                "false" | "no" | "off" | "0" | "f" | "n" => false,
                _ => {
                    self.problem(key, "Input should be a valid boolean, unable to interpret input");
                    default
                }
            },
            Some(_) => {
                self.problem(key, "Input should be a valid boolean");
                default
            }
        }
    }

    fn number(&mut self, key: &str, integer: bool) -> Option<f64> {
        let what = if integer { "Input should be a valid integer" } else { "Input should be a valid number" };
        let n = match self.get(key)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        match n {
            Some(n) if !integer || n.fract() == 0.0 => Some(n),
            _ => {
                self.problem(key, what);
                None
            }
        }
    }

    fn http(&mut self) -> Option<Http> {
        let mut http = Http::new("");
        match self.map.get("url") {
            None => self.problem("url", "Field required"),
            Some(Value::String(u)) => http.url = u.clone(),
            Some(_) => self.problem("url", "Input should be a valid string"),
        }
        http.tls_verification = match self.map.get("tls_verification") {
            None => TlsVerification::Full,
            // YAML reads a bare `off` as false.
            Some(Value::Bool(false)) => TlsVerification::Off,
            Some(Value::String(s)) if s == "full" => TlsVerification::Full,
            Some(Value::String(s)) if s == "ca_only" => TlsVerification::CaOnly,
            Some(Value::String(s)) if s == "off" => TlsVerification::Off,
            Some(_) => {
                self.problem("tls_verification", "Input should be 'full', 'ca_only' or 'off'");
                TlsVerification::Full
            }
        };
        http.ca_certificate = self.optional_string("ca_certificate");
        http.allow_insecure_http = self.boolean("allow_insecure_http", false);
        if let Some(n) = self.number("batch_size", true) {
            if n > 0.0 {
                http.batch_size = n as usize;
            } else {
                self.problem("batch_size", "Input should be greater than 0");
            }
        }
        if let Some(n) = self.number("timeout_seconds", false) {
            if n > 0.0 {
                http.timeout_seconds = n;
            } else {
                self.problem("timeout_seconds", "Input should be greater than 0");
            }
        }
        (!self.failed).then_some(http)
    }

    /// `HttpDestination._url`, a model validator: run once every field is valid.
    fn checked(&mut self, http: Option<Http>) -> Option<Http> {
        let http = http?;
        if self.failed {
            return None;
        }
        if let Err(e) = require_url(&http.url, http.allow_insecure_http) {
            self.model_problem(&format!("Value error, {e}"));
            return None;
        }
        if http.tls_verification == TlsVerification::CaOnly && http.ca_certificate.as_deref().is_none_or(str::is_empty) {
            self.model_problem("Value error, tls_verification ca_only trusts ca_certificate and nothing else, but ca_certificate is not set");
            return None;
        }
        if let Some(ca) = http.ca_certificate.as_deref().filter(|c| !c.is_empty()) {
            if http.tls_verification != TlsVerification::Off && crate::sinks::tls::certificates(ca).is_err() {
                self.model_problem("Value error, ca_certificate is not a PEM certificate");
                return None;
            }
        }
        Some(http)
    }

    fn headers(&mut self) -> Option<BTreeMap<String, String>> {
        match self.map.get("headers") {
            None => Some(BTreeMap::new()),
            Some(Value::Mapping(m)) => {
                let mut headers = BTreeMap::new();
                for (k, v) in m {
                    match (k.as_str(), v) {
                        (Some(k), Value::String(v)) => {
                            headers.insert(k.to_string(), v.clone());
                        }
                        (Some(k), _) => self.problem(&format!("headers.{k}"), "Input should be a valid string"),
                        (None, _) => self.problem("headers", "Keys should be strings"),
                    }
                }
                Some(headers)
            }
            Some(_) => {
                self.problem("headers", "Input should be a valid dictionary");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_text(yaml: &str) -> (Option<Destination>, Vec<String>) {
        let mut problems = Vec::new();
        let d = parse(&serde_yaml_ng::from_str(yaml).unwrap(), &mut problems);
        (d, problems)
    }

    #[test]
    fn every_type_reads_with_its_defaults() {
        let (d, p) = parse_text("{type: webhook, url: 'https://h/x', headers: {Authorization: Bearer t}}");
        assert!(p.is_empty(), "{p:?}");
        let Some(Destination::Webhook { http, headers }) = d else { panic!() };
        assert_eq!((http.batch_size, http.timeout_seconds, http.tls_verification), (100, 30.0, TlsVerification::Full));
        assert_eq!(headers["Authorization"], "Bearer t");
        let (d, p) = parse_text("{type: elasticsearch, url: 'https://es:9200', api_key: k, tls_verification: off}");
        assert!(p.is_empty(), "{p:?}");
        let Some(Destination::Elasticsearch { index, http, .. }) = d else { panic!() };
        assert_eq!((index.as_str(), http.tls_verification), (DEFAULT_INDEX, TlsVerification::Off));
        let (d, _) = parse_text("{type: splunk_hec, url: 'https://s:8088', token: t}");
        let Some(Destination::SplunkHec { source, sourcetype, index: None, .. }) = d else { panic!() };
        assert_eq!((source.as_str(), sourcetype.as_str()), (DEFAULT_HEC_SOURCE, DEFAULT_HEC_SOURCETYPE));
        let (d, _) = parse_text("{type: csv, path: out/agents.csv}");
        assert_eq!(d.unwrap().resolved(Path::new("/etc/deckard")), Destination::Csv { path: "/etc/deckard/out/agents.csv".into() });
    }

    #[test]
    fn problems_are_named_by_where_they_are() {
        let (_, p) = parse_text("{type: webhook, url: 'http://h/x'}");
        assert_eq!(p, ["  destination.webhook: Value error, must be https, got http; set allow_insecure_http to send over http"]);
        let (_, p) = parse_text("{type: webhook, url: 'https://h', batch_size: 0, extra: 1}");
        assert_eq!(p, ["  destination.webhook.extra: Extra inputs are not permitted", "  destination.webhook.batch_size: Input should be greater than 0"]);
        let (_, p) = parse_text("{type: elasticsearch, url: 'https://h', api_key: k, username: u}");
        assert_eq!(p, ["  destination.elasticsearch: Value error, set api_key, or username and password, not both"]);
        let (_, p) = parse_text("{type: elasticsearch, url: 'https://h', username: u}");
        assert_eq!(p, ["  destination.elasticsearch: Value error, set api_key, or both username and password"]);
        let (_, p) = parse_text("{type: elasticsearch, url: 'https://h', api_key: k, index: Logs}");
        assert!(p[0].starts_with("  destination.elasticsearch.index: Value error, must be lowercase"), "{p:?}");
        assert!(p[0].ends_with("' ,#:\\\\/*?\"<>|'") || p[0].contains("contain any of"), "{p:?}");
        let (_, p) = parse_text("{type: splunk_hec, url: 'https://h', tls_verification: ca_only}");
        assert_eq!(p, ["  destination.splunk_hec.token: Field required"]);
        let (_, p) = parse_text("{type: splunk_hec, url: 'https://h', token: t, tls_verification: ca_only}");
        assert_eq!(p, ["  destination.splunk_hec: Value error, tls_verification ca_only trusts ca_certificate and nothing else, but ca_certificate is not set"]);
        let (_, p) = parse_text("{type: splunk_hec, url: 'https://h', token: t, ca_certificate: nope}");
        assert_eq!(p, ["  destination.splunk_hec: Value error, ca_certificate is not a PEM certificate"]);
        let (_, p) = parse_text("{type: kafka}");
        assert!(p[0].contains("Input tag 'kafka' found"));
        let (_, p) = parse_text("{url: x}");
        assert_eq!(p, ["  destination: Unable to extract tag using discriminator 'type'"]);
        let (_, p) = parse_text("{type: csv, path: ' '}");
        assert_eq!(p, ["  destination.csv.path: Value error, must not be empty"]);
    }
}
