//! The engine's `discovery.yaml`.
//!
//! Port of engine 2.1.1161's `standalone/discovery_config.py`: `${NAME}` is read from the
//! environment over the parsed values and `{file: path}` from a file beside the config;
//! ids are minted as the engine mints them (UUIDv5 from names, so the same source has
//! the same id in both); a source's fields are split into settings and credentials by
//! the connector's declared secret keys; and the file is validated whole, every problem
//! named by where it is and never by what was there.
//!
//! ADDED FOR THE DESKTOP APP. `{secret: <key>}` is a third way to keep a value out of
//! the file: it is read from the `SecretStore` (the OS keychain), wherever `{file: path}`
//! may be used. `destination` may be left out (the app's own store takes every event),
//! and `sources` may be empty (a new install, before the first source is added). The
//! headless binary still asks for a destination, as the engine does.
//!
//! NOT PORTED: pydantic's exact wording for a wrong type, and the YAML self-reference
//! check (the YAML parser refuses a recursive alias by itself).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, bail};
use regex::Regex;
use serde::Deserialize;
use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::secrets::SecretStore;

/// The engine's namespace for minted ids (`_ID_NAMESPACE`).
pub const ID_NAMESPACE: Uuid = Uuid::from_u128(0xfb04595b_0284_4c6d_af3c_57dd3e1c5c0e);

/// `MIN_INTERVAL`: also the shortest `scan_timeout`.
pub const MIN_INTERVAL: Duration = Duration::from_secs(60);
/// `DEFAULT_SCAN_TIMEOUT`.
pub const DEFAULT_SCAN_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

/// `DiscoveryQueryLanguage`.
pub const QUERY_LANGUAGES: &[&str] = &["esql", "kql", "none", "spl"];

/// What the `{file: path}` and `{secret: key}` references in a value may be.
const FILE_KEY: &str = "file";
const SECRET_KEY: &str = "secret";

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Destination {
    Webhook {
        url: String,
        #[serde(default)]
        allow_insecure_http: bool,
        #[serde(default = "batch_size")]
        batch_size: usize,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

fn batch_size() -> usize {
    100
}

/// `ScheduleConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    pub interval: Duration,
    /// Scan once at startup rather than waiting out the first interval.
    pub run_on_start: bool,
    pub max_concurrent_scans: usize,
    pub scan_timeout: Duration,
}

impl Schedule {
    /// The engine's defaults around a given interval.
    pub fn every(interval: Duration) -> Self {
        Schedule { interval, run_on_start: true, max_concurrent_scans: 1, scan_timeout: DEFAULT_SCAN_TIMEOUT }
    }
}

/// A config as the engine loads it (`load`): a destination and at least one source.
pub struct Config {
    pub scans: Vec<Scan>,
    pub destination: Destination,
    pub emit_scan_outcomes: bool,
    pub schedule: Schedule,
}

/// A config as the desktop app loads it (`load_with`): perhaps no destination (the app's
/// own store takes every event) and perhaps no source yet.
pub struct AppConfig {
    pub scans: Vec<Scan>,
    pub destination: Option<Destination>,
    pub emit_scan_outcomes: bool,
    pub schedule: Schedule,
}

/// One (source, config) pair: `ResolvedScan`.
#[derive(Clone, PartialEq)]
pub struct Scan {
    pub source_name: String,
    pub source_id: String,
    pub config_id: String,
    pub config_name: String,
    pub vendor: String,
    /// The config's query: a SIEM search, or for `local` a catalog document ("" for the
    /// vendored one).
    pub query: String,
    pub query_language: String,
    pub lookback_window_seconds: i64,
    pub lookback_hours: i64,
    pub source_fields: BTreeMap<String, String>,
    pub credentials: BTreeMap<String, String>,
}

impl std::fmt::Debug for Scan {
    /// The credentials by key only, as `StandaloneSource.__repr_args__` shows them.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scan")
            .field("source_name", &self.source_name)
            .field("source_id", &self.source_id)
            .field("config_id", &self.config_id)
            .field("config_name", &self.config_name)
            .field("vendor", &self.vendor)
            .field("lookback_hours", &self.lookback_hours)
            .field("source_fields", &self.source_fields)
            .field("credentials", &self.credentials.keys().map(|k| format!("{k}=***")).collect::<Vec<_>>())
            .finish()
    }
}

impl AppConfig {
    /// `configs_with_gaps`: `source/config` for each config whose window is shorter than
    /// the interval, so whatever was seen only in the gap is never read.
    pub fn configs_with_gaps(&self) -> Vec<String> {
        let interval = self.schedule.interval.as_secs_f64();
        self.scans
            .iter()
            .filter(|s| s.lookback_window_seconds > 0 && (s.lookback_window_seconds as f64) < interval)
            .map(|s| format!("{}/{}", s.source_name, s.config_name))
            .collect()
    }
}

/// `_minted_id`: a UUIDv5 over the parts, joined with `:`.
pub fn mint_id(parts: &[&str]) -> String {
    Uuid::new_v5(&ID_NAMESPACE, parts.join(":").as_bytes()).to_string()
}

/// The source's id, as the engine mints one from its vendor and name.
pub fn source_id(vendor: &str, name: &str) -> String {
    mint_id(&[vendor, name])
}

/// A config's id, from its source's id and its name.
pub fn config_id(source_id: &str, config_name: &str) -> String {
    mint_id(&[source_id, config_name])
}

/// `lookback_window_seconds` to whole hours, rounded up.
pub fn lookback_hours(seconds: i64) -> i64 {
    (seconds as f64 / 3600.0).ceil() as i64
}

/// Which keys of a vendor's fields are credentials, or None for a vendor this build has
/// no connector for.
pub type SensitiveFields<'a> = &'a dyn Fn(&str) -> Option<&'static [&'static str]>;

/// Load a config file, as the engine's standalone mode does: None when it says
/// `enabled: false`. A `{secret: key}` in it is an error: see `load_with`.
pub fn load(path: &Path, sensitive_fields: SensitiveFields<'_>) -> Result<Option<Config>> {
    let Some(config) = load_with(path, sensitive_fields, None)? else { return Ok(None) };
    let mut problems = Vec::new();
    if config.scans.is_empty() {
        problems.push("  sources: List should have at least 1 item after validation, not 0");
    }
    if config.destination.is_none() {
        problems.push("  destination: Field required");
    }
    match config.destination {
        Some(destination) if problems.is_empty() => Ok(Some(Config {
            scans: config.scans,
            destination,
            emit_scan_outcomes: config.emit_scan_outcomes,
            schedule: config.schedule,
        })),
        _ => bail!("Discovery config {} is invalid:\n{}", path.display(), problems.join("\n")),
    }
}

/// The desktop app's load: `{secret: key}` references are read from `secrets`, and the
/// destination and sources may be absent.
pub fn load_with(
    path: &Path,
    sensitive_fields: SensitiveFields<'_>,
    secrets: Option<&dyn SecretStore>,
) -> Result<Option<AppConfig>> {
    let shown = path.display();
    let text = match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => bail!("Discovery config {shown} is not valid UTF-8"),
        },
        Err(e) => bail!("Cannot read discovery config {shown}: {}", strerror(&e)),
    };
    let raw: Value = match serde_yaml_ng::from_str(&text) {
        Ok(raw) => raw,
        // The location only: the error's text can quote the line, which may hold a secret.
        Err(e) => {
            let at = e.location().map(|l| format!(" at line {}, column {}", l.line(), l.column())).unwrap_or_default();
            bail!("Discovery config {shown} is not valid YAML{at}");
        }
    };
    let Value::Mapping(_) = raw else { bail!("Discovery config {shown} must be a YAML mapping") };
    match raw.get("enabled") {
        None | Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => return Ok(None),
        Some(_) => bail!("Discovery config {shown}: enabled must be true or false"),
    }

    let mut missing = BTreeSet::new();
    let mut raw = interpolate(raw, &mut missing);
    if !missing.is_empty() {
        bail!(
            "Discovery config {shown} references environment variable(s) that are not set: {}",
            missing.into_iter().collect::<Vec<_>>().join(", ")
        );
    }
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let unreadable = read_references(&mut raw, &base, secrets);
    if !unreadable.is_empty() {
        bail!("Discovery config {shown} is invalid:\n{}", unreadable.join("\n"));
    }
    let mut problems = Vec::new();
    let config = validate(&raw, sensitive_fields, &mut problems);
    match config {
        Some(config) if problems.is_empty() => {
            let gaps = config.configs_with_gaps();
            if !gaps.is_empty() {
                log::warn!(
                    "Config(s) {} look back less than the {} between scans, so agents seen only in the gap between \
                     windows are missed. Raise lookback_window_seconds to at least the interval.",
                    gaps.join(", "),
                    timedelta(config.schedule.interval)
                );
            }
            Ok(Some(config))
        }
        _ => bail!("Discovery config {shown} is invalid:\n{}", problems.join("\n")),
    }
}

/// Python's `str(timedelta)`, for messages: `1:00:00`, `1 day, 0:00:00`.
pub fn timedelta(d: Duration) -> String {
    let secs = d.as_secs();
    let (days, rest) = (secs / 86400, secs % 86400);
    let hms = format!("{}:{:02}:{:02}", rest / 3600, rest % 3600 / 60, rest % 60);
    match days {
        0 => hms,
        1 => format!("1 day, {hms}"),
        n => format!("{n} days, {hms}"),
    }
}

/// The OS's reason, as Python's `e.strerror` gives it: without the "(os error 2)".
fn strerror(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.find(" (os error") {
        Some(i) => text[..i].to_string(),
        None => text,
    }
}

fn env_reference() -> Regex {
    Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap()
}

/// `_interpolate`: `${NAME}` in every string, from the environment. A name that isn't
/// set is collected (and replaced with nothing).
fn interpolate(value: Value, missing: &mut BTreeSet<String>) -> Value {
    match value {
        Value::String(s) => {
            let reference = env_reference();
            let replaced = reference.replace_all(&s, |c: &regex::Captures| match std::env::var(&c[1]) {
                Ok(v) => v,
                Err(_) => {
                    missing.insert(c[1].to_string());
                    String::new()
                }
            });
            Value::String(replaced.into_owned())
        }
        Value::Sequence(items) => Value::Sequence(items.into_iter().map(|v| interpolate(v, missing)).collect()),
        Value::Mapping(map) => Value::Mapping(map.into_iter().map(|(k, v)| (k, interpolate(v, missing))).collect()),
        other => other,
    }
}

/// A `{file: path}` or `{secret: key}` reference, if `value` is one.
enum Reference<'a> {
    File(&'a str),
    Secret(&'a str),
}

fn reference(value: &Value) -> Option<Result<Reference<'_>, &'static str>> {
    let Value::Mapping(map) = value else { return None };
    if map.len() != 1 {
        return Some(Err("expected a string, {file: <path>} or {secret: <key>}"));
    }
    let (key, inner) = map.iter().next()?;
    Some(match (key.as_str(), inner.as_str()) {
        (Some(FILE_KEY), Some(path)) => Ok(Reference::File(path)),
        (Some(FILE_KEY), None) => Err("expected {file: <path>} with a string path"),
        (Some(SECRET_KEY), Some(key)) => Ok(Reference::Secret(key)),
        (Some(SECRET_KEY), None) => Err("expected {secret: <key>} with a string key"),
        _ => Err("expected a string, {file: <path>} or {secret: <key>}"),
    })
}

/// `resolve_path`: relative to the config's directory.
pub fn resolve_path(path: &str, base: &Path) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() { p.to_path_buf() } else { base.join(p) }
}

/// `read_file_reference`, and the store's value for a `{secret: key}`. The error names
/// the path or key and why, never anything that was in it.
fn read_reference(value: &Value, base: &Path, strip: bool, secrets: Option<&dyn SecretStore>) -> Option<Result<String, String>> {
    Some(match reference(value)? {
        Err(message) => Err(message.to_string()),
        Ok(Reference::File(file)) => {
            let path = resolve_path(file, base);
            match std::fs::read(&path) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(text) if strip => Ok(text.trim().to_string()),
                    Ok(text) => Ok(text),
                    Err(_) => Err(format!("{} is not valid UTF-8", path.display())),
                },
                Err(e) => Err(format!("could not read {}: {}", path.display(), strerror(&e))),
            }
        }
        Ok(Reference::Secret(key)) => match secrets {
            None => Err(format!("secret '{key}' cannot be read: no secret store is available here")),
            Some(store) => match store.get(key) {
                Ok(Some(v)) if strip => Ok(v.trim().to_string()),
                Ok(Some(v)) => Ok(v),
                Ok(None) => Err(format!("secret '{key}' is not in the secret store")),
                // The store's own message names the store and the key, not a value.
                Err(e) => Err(format!("secret '{key}' could not be read: {}", e.0)),
            },
        },
    })
}

/// `_read_source_files`: replace each `{file: path}` (and `{secret: key}`) field value,
/// query and destination value with what it names, in place. One line per one that could
/// not be read.
fn read_references(raw: &mut Value, base: &Path, secrets: Option<&dyn SecretStore>) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(Value::Sequence(sources)) = raw.get_mut("sources") {
        for (i, source) in sources.iter_mut().enumerate() {
            for (list, key, strip) in [("fields", "value", true), ("configs", "query", false)] {
                let Some(Value::Sequence(entries)) = source.get_mut(list) else { continue };
                for (j, entry) in entries.iter_mut().enumerate() {
                    let Some(value) = entry.get_mut(key) else { continue };
                    match read_reference(value, base, strip, secrets) {
                        None => {}
                        Some(Ok(text)) => *value = Value::String(text),
                        Some(Err(e)) => problems.push(format!("  sources.{i}.{list}.{j}.{key}: {e}")),
                    }
                }
            }
        }
    }
    if let Some(destination) = raw.get_mut("destination") {
        read_nested(destination, "destination", base, secrets, &mut problems);
    }
    problems
}

/// A destination's credentials can be references anywhere in it: a token, a header.
fn read_nested(value: &mut Value, at: &str, base: &Path, secrets: Option<&dyn SecretStore>, problems: &mut Vec<String>) {
    if let Some(read) = read_reference(value, base, true, secrets) {
        match read {
            Ok(text) => *value = Value::String(text),
            // Not a reference after all (a mapping of several keys): look inside it.
            Err(_) if !is_reference_shaped(value) => {}
            Err(e) => {
                problems.push(format!("  {at}: {e}"));
                return;
            }
        }
    }
    match value {
        Value::Mapping(map) => {
            for (k, v) in map.iter_mut() {
                let key = k.as_str().map(str::to_string).unwrap_or_else(|| "?".into());
                read_nested(v, &format!("{at}.{key}"), base, secrets, problems);
            }
        }
        Value::Sequence(items) => {
            for (i, v) in items.iter_mut().enumerate() {
                read_nested(v, &format!("{at}.{i}"), base, secrets, problems);
            }
        }
        _ => {}
    }
}

fn is_reference_shaped(value: &Value) -> bool {
    matches!(value, Value::Mapping(m) if m.len() == 1
        && m.keys().next().and_then(Value::as_str).is_some_and(|k| k == FILE_KEY || k == SECRET_KEY))
}

/// `config_fingerprint`: a digest of the config file, every file its references read and
/// every stored secret it names, so a changed secret counts as a changed config even when
/// the text is the same. Never fails: what cannot be read is left for the load to report.
pub fn fingerprint(path: &Path, secrets: Option<&dyn SecretStore>) -> String {
    let mut digest = Sha256::new();
    let Ok(text) = std::fs::read(path) else { return String::new() };
    digest.update(&text);
    let hex = |d: Sha256| d.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    let Ok(raw) = serde_yaml_ng::from_slice::<Value>(&text) else { return hex(digest) };
    let raw = interpolate(raw, &mut BTreeSet::new());
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let add = |value: &Value, digest: &mut Sha256| match reference(value) {
        Some(Ok(Reference::File(file))) => {
            let referenced = resolve_path(file, &base);
            digest.update(referenced.to_string_lossy().as_bytes());
            match std::fs::read(&referenced) {
                Ok(bytes) => digest.update(&bytes),
                Err(_) => digest.update(b"\0unreadable"),
            }
        }
        Some(Ok(Reference::Secret(key))) => {
            digest.update(b"\0secret:");
            digest.update(key.as_bytes());
            match secrets.map(|s| s.get(key)) {
                Some(Ok(Some(value))) => digest.update(Sha256::digest(value.as_bytes())),
                _ => digest.update(b"\0unreadable"),
            }
        }
        _ => {}
    };
    if let Some(Value::Sequence(sources)) = raw.get("sources") {
        for source in sources {
            for list in ["fields", "configs"] {
                if let Some(Value::Sequence(entries)) = source.get(list) {
                    for entry in entries {
                        for key in ["value", "query"] {
                            if let Some(v) = entry.get(key) {
                                add(v, &mut digest);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut stack: Vec<&Value> = raw.get("destination").into_iter().collect();
    while let Some(value) = stack.pop() {
        if is_reference_shaped(value) {
            add(value, &mut digest);
            continue;
        }
        match value {
            Value::Mapping(m) => stack.extend(m.values().collect::<Vec<_>>().into_iter().rev()),
            Value::Sequence(s) => stack.extend(s.iter().rev()),
            _ => {}
        }
    }
    hex(digest)
}

// --- Validation --------------------------------------------------------------------

/// The config as a scan reads it, or None with `problems` saying why, one line each.
fn validate(raw: &Value, sensitive_fields: SensitiveFields<'_>, problems: &mut Vec<String>) -> Option<AppConfig> {
    let map = raw.as_mapping()?;
    let allowed = ["version", "enabled", "schedule", "sources", "destination", "emit_scan_outcomes"];
    extra_keys(map, &allowed, "", problems);
    match map.get("version") {
        Some(Value::Number(n)) if n.as_u64() == Some(1) => {}
        None => problems.push("  version: Field required".into()),
        Some(_) => problems.push("  version: Input should be 1".into()),
    }
    let schedule = match map.get("schedule") {
        None => {
            problems.push("  schedule: Field required".into());
            None
        }
        Some(value) => schedule(value, problems),
    };
    let emit_scan_outcomes = boolean(map.get("emit_scan_outcomes"), true, "emit_scan_outcomes", problems);
    let destination = match map.get("destination") {
        None | Some(Value::Null) => None,
        Some(value) => match serde_yaml_ng::from_value::<Destination>(value.clone()) {
            Ok(d) => {
                let Destination::Webhook { url, allow_insecure_http, .. } = &d;
                let scheme = url.split("://").next().unwrap_or_default().to_lowercase();
                if !(scheme == "https" || (*allow_insecure_http && scheme == "http")) {
                    problems.push("  destination.webhook.url: must be https".into());
                }
                Some(d)
            }
            // serde's message names the field and the expected type; it can quote a
            // variant name, which is the file's text but never a secret's value.
            Err(e) => {
                problems.push(format!("  destination: {}", first_line(&e.to_string())));
                None
            }
        },
    };
    let mut scans = Vec::new();
    match map.get("sources") {
        None | Some(Value::Null) => {}
        Some(Value::Sequence(sources)) => {
            let mut names = Vec::new();
            for (i, source) in sources.iter().enumerate() {
                if let Some(name) = source.get("name").and_then(Value::as_str) {
                    names.push(name.to_string());
                }
                if let Some(resolved) = validate_source(source, sensitive_fields, &format!("sources.{i}"), problems) {
                    scans.extend(resolved);
                }
            }
            let repeated = repeated(&names);
            if !repeated.is_empty() {
                problems.push(format!("  <file>: Value error, source name(s) {} are used more than once", repeated.join(", ")));
            }
        }
        Some(_) => problems.push("  sources: Input should be a valid list".into()),
    }
    let schedule = schedule?;
    Some(AppConfig { scans, destination, emit_scan_outcomes, schedule })
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or_default()
}

fn extra_keys(map: &Mapping, allowed: &[&str], at: &str, problems: &mut Vec<String>) {
    for key in map.keys() {
        let name = key.as_str().unwrap_or("?");
        if !allowed.contains(&name) {
            problems.push(format!("  {at}{name}: Extra inputs are not permitted"));
        }
    }
}

fn boolean(value: Option<&Value>, default: bool, at: &str, problems: &mut Vec<String>) -> bool {
    match value {
        None => default,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            problems.push(format!("  {at}: Input should be a valid boolean"));
            default
        }
    }
}

fn repeated(items: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut twice = BTreeSet::new();
    for item in items {
        if !seen.insert(item.clone()) {
            twice.insert(item.clone());
        }
    }
    twice.into_iter().collect()
}

/// `_duration`: `90s`, `15m`, `6h`, `1d`, or a number of seconds.
pub fn parse_duration(value: &Value) -> Result<Duration, String> {
    const EXPECTED: &str = "expected a duration like 15m, 6h or 1d";
    match value {
        Value::Number(n) => {
            let secs = n.as_f64().ok_or(EXPECTED)?;
            Duration::try_from_secs_f64(secs).map_err(|_| "duration is too long".to_string())
        }
        Value::String(s) => {
            let re = Regex::new(r"^\s*(\d+)\s*([smhd])\s*$").unwrap();
            let c = re.captures(s).ok_or(EXPECTED)?;
            let amount: u64 = c[1].parse().map_err(|_| "duration is too long")?;
            let unit = match &c[2] {
                "s" => 1,
                "m" => 60,
                "h" => 3600,
                _ => 86400,
            };
            amount.checked_mul(unit).map(Duration::from_secs).ok_or_else(|| "duration is too long".to_string())
        }
        _ => Err(EXPECTED.into()),
    }
}

fn schedule(value: &Value, problems: &mut Vec<String>) -> Option<Schedule> {
    let Some(map) = value.as_mapping() else {
        problems.push("  schedule: Input should be a valid dictionary or instance of ScheduleConfig".into());
        return None;
    };
    let before = problems.len();
    extra_keys(map, &["interval", "run_on_start", "max_concurrent_scans", "scan_timeout"], "schedule.", problems);
    let mut duration = |key: &str, default: Option<Duration>| -> Option<Duration> {
        let d = match (map.get(key), default) {
            (None, Some(d)) => return Some(d),
            (None, None) => {
                problems.push(format!("  schedule.{key}: Field required"));
                return None;
            }
            (Some(v), _) => parse_duration(v),
        };
        match d {
            Ok(d) if d < MIN_INTERVAL => {
                problems.push(format!("  schedule.{key}: Value error, must be at least {}", timedelta(MIN_INTERVAL)));
                None
            }
            Ok(d) => Some(d),
            Err(e) => {
                problems.push(format!("  schedule.{key}: Value error, {e}"));
                None
            }
        }
    };
    let interval = duration("interval", None);
    let scan_timeout = duration("scan_timeout", Some(DEFAULT_SCAN_TIMEOUT));
    let run_on_start = boolean(map.get("run_on_start"), true, "schedule.run_on_start", problems);
    let max_concurrent_scans = match map.get("max_concurrent_scans") {
        None => 1,
        Some(Value::Number(n)) if n.as_i64().is_some_and(|n| n > 0) => n.as_i64().unwrap() as usize,
        Some(Value::Number(n)) if n.as_i64().is_some() => {
            problems.push("  schedule.max_concurrent_scans: Input should be greater than 0".into());
            1
        }
        Some(_) => {
            problems.push("  schedule.max_concurrent_scans: Input should be a valid integer".into());
            1
        }
    };
    if problems.len() > before {
        return None;
    }
    Some(Schedule { interval: interval?, run_on_start, max_concurrent_scans, scan_timeout: scan_timeout? })
}

fn string<'a>(value: Option<&'a Value>, at: &str, problems: &mut Vec<String>) -> Option<&'a str> {
    match value {
        Some(Value::String(s)) => Some(s),
        None => {
            problems.push(format!("  {at}: Field required"));
            None
        }
        Some(_) => {
            problems.push(format!("  {at}: Input should be a valid string"));
            None
        }
    }
}

/// `StandaloneSource` and `resolve_source`: one source's (source, config) pairs, its
/// fields split into settings and credentials.
fn validate_source(
    source: &Value,
    sensitive_fields: SensitiveFields<'_>,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<Vec<Scan>> {
    let Some(map) = source.as_mapping() else {
        problems.push(format!("  {at}: Input should be a valid dictionary or instance of StandaloneSource"));
        return None;
    };
    let before = problems.len();
    let name = string(map.get("name"), &format!("{at}.name"), problems);
    let vendor = string(map.get("vendor"), &format!("{at}.vendor"), problems);
    let mut fields: Vec<(String, String)> = Vec::new();
    match map.get("fields") {
        Some(Value::Sequence(items)) => {
            for (j, item) in items.iter().enumerate() {
                let key = string(item.get("key"), &format!("{at}.fields.{j}.key"), problems);
                let value = string(item.get("value"), &format!("{at}.fields.{j}.value"), problems);
                if let (Some(k), Some(v)) = (key, value) {
                    fields.push((k.to_string(), v.to_string()));
                }
            }
        }
        None => problems.push(format!("  {at}.fields: Field required")),
        Some(_) => problems.push(format!("  {at}.fields: Input should be a valid list")),
    }
    struct ConfigSpec {
        name: String,
        query: String,
        query_language: String,
        lookback_window_seconds: i64,
    }
    let mut configs = Vec::new();
    match map.get("configs") {
        Some(Value::Sequence(items)) if items.is_empty() => {
            problems.push(format!("  {at}.configs: List should have at least 1 item after validation, not 0"));
        }
        Some(Value::Sequence(items)) => {
            for (j, item) in items.iter().enumerate() {
                let here = format!("{at}.configs.{j}");
                let Some(config) = item.as_mapping() else {
                    problems.push(format!("  {here}: Input should be a valid dictionary"));
                    continue;
                };
                let derived: Vec<&str> = ["discovery_source_id", "source_fields", "vendor"]
                    .into_iter()
                    .filter(|k| config.contains_key(*k))
                    .collect();
                if !derived.is_empty() {
                    problems.push(format!(
                        "  {at}: Value error, {} come(s) from the source and cannot be set on one of its configs",
                        derived.join(", ")
                    ));
                    continue;
                }
                let name = string(config.get("name"), &format!("{here}.name"), problems);
                let query = match config.get("query") {
                    None | Some(Value::Null) => Some(""),
                    other => string(other, &format!("{here}.query"), problems),
                };
                let language = string(config.get("query_language"), &format!("{here}.query_language"), problems);
                let lookback = match config.get("lookback_window_seconds") {
                    Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64(),
                    None => {
                        problems.push(format!("  {here}.lookback_window_seconds: Field required"));
                        None
                    }
                    Some(_) => {
                        problems.push(format!("  {here}.lookback_window_seconds: Input should be a valid integer"));
                        None
                    }
                };
                if let (Some(name), Some(query), Some(language), Some(lookback)) = (name, query, language, lookback) {
                    configs.push(ConfigSpec {
                        name: name.into(),
                        query: query.into(),
                        query_language: language.into(),
                        lookback_window_seconds: lookback,
                    });
                }
            }
        }
        None => problems.push(format!("  {at}.configs: Field required")),
        Some(_) => problems.push(format!("  {at}.configs: Input should be a valid list")),
    }
    if problems.len() > before {
        return None;
    }
    let (name, vendor) = (name?, vendor?);
    let Some(secret_keys) = sensitive_fields(vendor) else {
        problems.push(format!("  {at}.vendor: Value error, this engine has no connector for vendor '{vendor}'"));
        return None;
    };
    let keys: Vec<String> = fields.iter().map(|(k, _)| k.clone()).collect();
    let twice = repeated(&keys);
    if !twice.is_empty() {
        problems.push(format!("  {at}: Value error, field(s) {} are set more than once", twice.join(", ")));
    }
    let names: Vec<String> = configs.iter().map(|c| c.name.clone()).collect();
    let twice = repeated(&names);
    if !twice.is_empty() {
        problems.push(format!("  {at}: Value error, config name(s) {} are used more than once", twice.join(", ")));
    }
    for config in &configs {
        if !QUERY_LANGUAGES.contains(&config.query_language.as_str()) {
            problems.push(format!(
                "  {at}: Value error, config '{}': query_language must be one of {}",
                config.name,
                QUERY_LANGUAGES.join(", ")
            ));
        }
    }
    if problems.len() > before {
        return None;
    }
    let (credentials, settings): (Vec<_>, Vec<_>) = fields.into_iter().partition(|(k, _)| secret_keys.contains(&k.as_str()));
    let source_fields: BTreeMap<_, _> = settings.into_iter().collect();
    let credentials: BTreeMap<_, _> = credentials.into_iter().collect();
    let source_id = source_id(vendor, name);
    Some(
        configs
            .into_iter()
            .map(|config| Scan {
                source_name: name.to_string(),
                config_id: config_id(&source_id, &config.name),
                source_id: source_id.clone(),
                config_name: config.name,
                vendor: vendor.to_string(),
                query: config.query,
                query_language: config.query_language,
                lookback_window_seconds: config.lookback_window_seconds,
                lookback_hours: lookback_hours(config.lookback_window_seconds),
                source_fields: source_fields.clone(),
                credentials: credentials.clone(),
            })
            .collect(),
    )
}

/// `source_from_values` + `resolve_source`: a source given as values, as Test
/// Connection takes one; nothing in it is read as a reference.
pub fn source_from_values(raw: &Value, sensitive_fields: SensitiveFields<'_>) -> Result<Vec<Scan>, String> {
    let mut problems = Vec::new();
    match validate_source(raw, sensitive_fields, "source", &mut problems) {
        Some(scans) if problems.is_empty() => Ok(scans),
        _ => Err(format!("The source is invalid:\n{}", problems.join("\n"))),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    fn sensitive(vendor: &str) -> Option<&'static [&'static str]> {
        match vendor {
            "aws_bedrock" => Some(&["access_key_id", "secret_access_key"]),
            "local" => Some(&[]),
            _ => None,
        }
    }

    fn write(dir: &Path, text: &str) -> PathBuf {
        let path = dir.join("discovery.yaml");
        std::fs::write(&path, text).unwrap();
        path
    }

    const BASE: &str = "version: 1\nschedule: {interval: 1h}\n";

    #[test]
    fn a_secret_reference_reads_the_store_and_never_reaches_an_error() {
        let dir = tempdir();
        let path = write(
            &dir,
            &format!(
                "{BASE}sources:\n  - name: b\n    vendor: aws_bedrock\n    fields:\n      - {{key: regions, value: us-east-1}}\n      \
                 - {{key: access_key_id, value: {{secret: b.access_key_id}}}}\n      - {{key: secret_access_key, value: {{secret: \
                 b.secret_access_key}}}}\n    configs:\n      - {{name: default, query: '', query_language: none, \
                 lookback_window_seconds: 86400}}\n"
            ),
        );
        let store = MemorySecrets::default();
        store.set("b.access_key_id", " AKIAEXAMPLEKEY \n").unwrap();
        let err = load_with(&path, &sensitive, Some(&store)).err().unwrap().to_string();
        assert!(err.contains("secret 'b.secret_access_key' is not in the secret store"), "{err}");
        assert!(!err.contains("AKIAEXAMPLEKEY"));
        store.set("b.secret_access_key", "s3cr3tvalue").unwrap();
        let config = load_with(&path, &sensitive, Some(&store)).unwrap().unwrap();
        assert_eq!(config.scans[0].credentials["access_key_id"], "AKIAEXAMPLEKEY");
        assert!(!format!("{:?}", config.scans[0]).contains("s3cr3tvalue"));
        // Without a store, the reference is an error, not an empty credential.
        assert!(load_with(&path, &sensitive, None).is_err());
        // A changed secret changes the fingerprint.
        let before = fingerprint(&path, Some(&store));
        store.set("b.secret_access_key", "other").unwrap();
        assert_ne!(before, fingerprint(&path, Some(&store)));
    }

    #[test]
    fn the_schedule_is_validated_as_the_engine_validates_it() {
        let dir = tempdir();
        let path = write(&dir, "version: 1\nschedule: {interval: 30s, max_concurrent_scans: 0, typo: 1}\n");
        let err = load(&path, &sensitive).err().unwrap().to_string();
        assert!(err.contains("schedule.interval: Value error, must be at least 0:01:00"), "{err}");
        assert!(err.contains("schedule.max_concurrent_scans: Input should be greater than 0"), "{err}");
        assert!(err.contains("schedule.typo: Extra inputs are not permitted"), "{err}");
        let path = write(&dir, "version: 1\nschedule: {interval: 6h, scan_timeout: 90}\nsources: []\n");
        let err = load(&path, &sensitive).err().unwrap().to_string();
        assert!(err.contains("sources: List should have at least 1 item") && err.contains("destination: Field required"), "{err}");
        let config = load_with(&path, &sensitive, None).unwrap().unwrap();
        assert_eq!(config.schedule.interval, Duration::from_secs(6 * 3600));
        assert_eq!(config.schedule.scan_timeout, Duration::from_secs(90));
        assert!(config.schedule.run_on_start);
        assert!(config.destination.is_none());
    }

    #[test]
    fn duplicates_unknown_vendors_and_derived_keys_are_refused() {
        let dir = tempdir();
        let path = write(
            &dir,
            &format!(
                "{BASE}sources:\n  - name: a\n    vendor: local\n    fields: [{{key: k, value: x}}, {{key: k, value: y}}]\n    \
                 configs: [{{name: c, query_language: none, lookback_window_seconds: 1, vendor: local}}]\n  - name: a\n    \
                 vendor: jamf\n    fields: []\n    configs: [{{name: c, query_language: sql, lookback_window_seconds: 1}}]\n"
            ),
        );
        let err = load(&path, &sensitive).err().unwrap().to_string();
        assert!(err.contains("vendor come(s) from the source"), "{err}");
        assert!(err.contains("no connector for vendor 'jamf'"), "{err}");
        assert!(err.contains("source name(s) a are used more than once"), "{err}");
    }

    #[test]
    fn missing_environment_variables_are_named_together() {
        let dir = tempdir();
        let path = write(&dir, "version: 1\nschedule: {interval: '${DECKARD_TEST_UNSET_B}'}\nx: ${DECKARD_TEST_UNSET_A}\n");
        let err = load(&path, &sensitive).err().unwrap().to_string();
        assert!(err.ends_with("not set: DECKARD_TEST_UNSET_A, DECKARD_TEST_UNSET_B"), "{err}");
    }

    #[test]
    fn durations_read_as_the_engine_reads_them() {
        let d = |s: &str| parse_duration(&serde_yaml_ng::from_str(s).unwrap());
        assert_eq!(d("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(d("' 15m '"), Ok(Duration::from_secs(900)));
        assert_eq!(d("1d"), Ok(Duration::from_secs(86400)));
        assert_eq!(d("120"), Ok(Duration::from_secs(120)));
        assert!(d("true").is_err());
        assert!(d("1w").is_err());
        assert_eq!(timedelta(Duration::from_secs(90061)), "1 day, 1:01:01");
    }

    pub(crate) fn tempdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("deckard-core-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
