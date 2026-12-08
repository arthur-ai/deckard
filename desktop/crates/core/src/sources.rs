//! M2 CONTRACT: editing sources and testing a connection, ported from
//! `standalone/sources.py` and the control API's `/source-types` and `/sources/test`, and
//! from the Compose viewer's `sources.mjs` for editing the file.
//!
//! The app's Sources screen is built from `source_types()`, writes through
//! `add`/`update`/`remove` (the scheduler picks the change up), and tests with `test`.
//!
//! THE FILE STAYS THE USER'S. A source's text is found in the config and only that is
//! replaced: every other line, comment and blank stays as it was, byte for byte. An
//! edited source is written out afresh, so comments inside it are lost; an added one goes
//! after the last source; a removed one takes the comment lines directly above it.
//!
//! SECRETS GO IN THE SECRET STORE, NEVER IN THE FILE. A secret typed into the form is
//! stored as `<source>.<field>` and the file says `{secret: <source>.<field>}`. One left
//! blank when editing keeps whatever the file has. `list` never reads a secret back.
//!
//! NOTHING TYPED BECOMES A REFERENCE. `${NAME}` in a config value is read from the
//! environment, so a typed value containing `${` is refused, unless it is the reference
//! the file already had, sent back unchanged.
//!
//! A TEST OF A CONFIGURED SOURCE MAY USE ITS STORED SECRETS (`keep_secrets_from`), but
//! only where that source sends them; and a test with no credentials at all, which would
//! run as this machine's own cloud login, is refused unless a source configured that way
//! already exists, or this process has opted in with `ambient::allow_own_identity`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value as Json;
use serde_yaml_ng::Value;

use crate::config::{self, Scan};
use crate::secrets::SecretStore;
use crate::{Event, Sink, SinkError, ambient, registry};

#[derive(Debug, Clone)]
pub enum FieldKind {
    Text,
    /// Stored in the SecretStore, never written to the config file.
    Secret,
    Select(Vec<String>),
    Bool,
    /// Several values, e.g. regions. Written comma-separated, as the engine reads it.
    List,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    pub required: bool,
    pub help: String,
}

/// One vendor's form, as the engine's source types give it.
#[derive(Debug, Clone)]
pub struct SourceType {
    pub vendor: String,
    pub label: String,
    pub fields: Vec<Field>,
    /// True when the source can run with no credential fields, as the user's own
    /// cloud login (AWS profile or SSO, Google ADC).
    pub ambient_credentials: bool,
    /// What it scans, as the catalog groups sources: `cloud`, `endpoint`, `siem` or
    /// `network`.
    pub class: String,
    /// Not generally available yet.
    pub preview: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SourceDraft {
    pub name: String,
    pub vendor: String,
    /// Non-secret fields. Secrets go in `secrets`; an empty secret on update keeps the
    /// stored one, as the engine's `keep_secrets_from` does. On update a key left out
    /// keeps the file's value; a key given as "" removes it.
    ///
    /// From `list`: a field read from `{file: path}` is left out (so an update keeps it).
    pub fields: BTreeMap<String, String>,
    /// From `list`: the secret fields that have a value, each mapped to "" (never the
    /// value).
    pub secrets: BTreeMap<String, String>,
    /// On update and in a test of a configured source: secret fields to drop rather than
    /// keep, with the values stored for them. Switching a source to the user's own login
    /// sets every secret field here; otherwise the stored keys would stay in use while the
    /// app says the scan runs as the user.
    pub clear_secrets: BTreeSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TestResult {
    pub ok: bool,
    /// What the user reads: what was reached, or why not. Never a credential.
    pub message: String,
    /// `DiscoverySourceTestErrorCategory` when it failed: configuration,
    /// authentication, authorization, vendor_error, timeout, internal.
    pub category: Option<String>,
    /// The HTTP status the vendor answered with, when it failed with one.
    pub vendor_status_code: Option<u16>,
    /// The first agents the source returned (at most `PREVIEW_LIMIT`), redacted.
    pub rows: Vec<Json>,
    /// More rows were there, or the test stopped at its deadline.
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct SourceError(pub String);

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceError {}

fn err<T>(message: impl Into<String>) -> Result<T, SourceError> {
    Err(SourceError(message.into()))
}

/// Rows a test shows: enough to see the source answered with agents in it.
pub const PREVIEW_LIMIT: usize = 20;
/// `PREVIEW_DEADLINE_SECONDS`.
pub const PREVIEW_DEADLINE: Duration = Duration::from_secs(120);
/// `MAX_ERROR_MESSAGE_LENGTH`.
const MAX_ERROR_MESSAGE_LENGTH: usize = 2000;
const MAX_VALUE: usize = 64 * 1024;

/// The vendors whose connector here can run as the user's own cloud login.
const AMBIENT_VENDORS: &[&str] = &["aws_bedrock", "gcp_vertex"];

/// `SECRET_DESTINATION_FIELDS`: for each vendor, the fields that decide where its
/// connector sends its secrets. A vendor missing here is treated as if every field did.
fn secret_destination_fields(vendor: &str) -> Option<&'static [&'static str]> {
    Some(match vendor {
        "aws_bedrock" | "aws_containers" | "aws_ec2" | "aws_network" => &[],
        "azure_ai_foundry" => &["project_endpoint", "tenant_id"],
        "azure_api_management" => &["tenant_id"],
        "elastic_security" => &["elasticsearch_url", "ca_certificate", "tls_verification"],
        "gcp_agent_registry" | "gcp_compute_engine" | "gcp_containers" | "gcp_network" | "gcp_vertex" => &[],
        "jamf_pro" => &["base_url"],
        "kong" | "litellm" | "splunk_enterprise" => &["base_url", "ca_certificate", "tls_verification"],
        "local" | "vercel_ai" => &[],
        "wiz" => &["api_endpoint_url", "auth_environment"],
        _ => return None,
    })
}

/// The config file the scheduler runs, for `test` to find configured sources in. Set by
/// `Scheduler::start` and by every edit here.
fn current() -> &'static Mutex<Option<PathBuf>> {
    static CURRENT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    CURRENT.get_or_init(|| Mutex::new(None))
}

pub fn set_current_config(path: &Path) {
    *current().lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
}

fn current_config() -> Option<PathBuf> {
    current().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One edit of the file at a time.
pub(crate) fn file_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn name_re() -> Regex {
    Regex::new(r"(?i)^[a-z0-9][a-z0-9._-]{0,62}$").unwrap()
}

fn key_re() -> Regex {
    Regex::new(r"(?i)^[a-z0-9_]{1,64}$").unwrap()
}

fn env_ref(value: &str) -> bool {
    Regex::new(r"\$\{[A-Za-z_][A-Za-z0-9_]*\}").unwrap().is_match(value)
}

/// The store key a source's secret field is kept under.
pub fn secret_key(source_name: &str, field: &str) -> String {
    format!("{source_name}.{field}")
}

fn sensitive(vendor: &str) -> Option<&'static [&'static str]> {
    registry::sensitive_fields(vendor)
}

// --- Source types ------------------------------------------------------------------

const SOURCE_TYPES_JSON: &str = include_str!("source_types.json");

/// Every vendor this build can scan, with its form, by display name.
pub fn source_types() -> Vec<SourceType> {
    let snapshot: Json = serde_json::from_str(SOURCE_TYPES_JSON).expect("source_types.json");
    let mut types: Vec<SourceType> = snapshot["source_types"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(vendor, _)| sensitive(vendor).is_some())
        .map(|(vendor, entry)| SourceType {
            vendor: vendor.clone(),
            label: entry["display_name"].as_str().unwrap_or(vendor).to_string(),
            fields: entry["fields"].as_array().into_iter().flatten().map(field_of).collect(),
            ambient_credentials: AMBIENT_VENDORS.contains(&vendor.as_str()),
            class: entry["source_class"].as_str().unwrap_or("cloud").to_string(),
            preview: entry["availability"].as_str() == Some("preview"),
        })
        .collect();
    types.sort_by_key(|t| t.label.to_lowercase());
    types
}

fn field_of(f: &Json) -> Field {
    let key = f["name"].as_str().unwrap_or_default().to_string();
    let help = f["description"].as_str().unwrap_or_default().to_string();
    let allowed: Vec<String> =
        f["allowed_values"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let kind = if f["is_sensitive"].as_bool() == Some(true) {
        FieldKind::Secret
    } else if allowed == ["true", "false"] {
        FieldKind::Bool
    } else if !allowed.is_empty() {
        FieldKind::Select(allowed)
    } else if help.contains("comma-separated") {
        FieldKind::List
    } else {
        FieldKind::Text
    };
    let mut label = key.replace('_', " ");
    if let Some(first) = label.get(0..1) {
        label = first.to_uppercase() + &label[1..];
    }
    for (word, caps) in [(" id", " ID"), (" arn", " ARN"), (" url", " URL"), ("Url", "URL"), (" tls", " TLS")] {
        if label.ends_with(word) || label.contains(&format!("{word} ")) {
            label = label.replace(word, caps);
        }
    }
    Field { key, label, kind, required: f["is_optional"].as_bool() == Some(false), help }
}

// --- Reading the file ----------------------------------------------------------------

fn read(path: &Path) -> Result<String, SourceError> {
    std::fs::read_to_string(path).map_err(|e| SourceError(format!("Can't read {} ({e})", path.display())))
}

fn parse(text: &str) -> Result<Vec<Value>, SourceError> {
    let raw: Value = serde_yaml_ng::from_str(text).map_err(|e| {
        let at = e.location().map(|l| format!(" at line {}, column {}", l.line(), l.column())).unwrap_or_default();
        SourceError(format!("The discovery config isn't valid YAML{at}"))
    })?;
    match raw.get("sources") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Sequence(items)) => Ok(items.clone()),
        Some(_) => err("The discovery config's sources: isn't a list; edit it by hand"),
    }
}

fn str_of<'a>(item: &'a Value, key: &str) -> &'a str {
    item.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The sources the config file holds, with no secret's value.
pub fn list(config_path: &Path) -> Result<Vec<SourceDraft>, SourceError> {
    set_current_config(config_path);
    let items = parse(&read(config_path)?)?;
    Ok(items
        .iter()
        .map(|item| {
            let vendor = str_of(item, "vendor").to_string();
            let secret = sensitive(&vendor).unwrap_or_default();
            let mut draft = SourceDraft { name: str_of(item, "name").to_string(), vendor, ..Default::default() };
            for f in item.get("fields").and_then(Value::as_sequence).into_iter().flatten() {
                let key = str_of(f, "key").to_string();
                let value = f.get("value");
                if secret.contains(&key.as_str()) {
                    if value.is_some_and(|v| !matches!(v, Value::Null) && v.as_str() != Some("")) {
                        draft.secrets.insert(key, String::new());
                    }
                } else if let Some(text) = value.and_then(scalar_text) {
                    draft.fields.insert(key, text);
                }
            }
            draft
        })
        .collect())
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

// --- Where each source's text is ---------------------------------------------------

/// Where `sources:` is in the text, and each item's span.
struct Layout {
    /// The `sources:` line: its start and end (after the newline).
    key_line: Option<(usize, usize)>,
    /// The column every item's `-` is at.
    indent: usize,
    items: Vec<Span>,
}

#[derive(Clone, Copy)]
struct Span {
    /// The start of the item's `-` line, and the end of its last line (after its newline).
    start: usize,
    end: usize,
}

struct Line<'a> {
    start: usize,
    end: usize,
    text: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for piece in text.split_inclusive('\n') {
        let end = start + piece.len();
        out.push(Line { start, end, text: piece.trim_end_matches(['\n', '\r']) });
        start = end;
    }
    out
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A line that is only a comment or blank.
fn is_trivia(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn is_item(line: &str, indent: usize) -> bool {
    indent_of(line) == indent && {
        let rest = &line[indent..];
        rest == "-" || rest.starts_with("- ") || rest.starts_with("-\t")
    }
}

fn layout(text: &str) -> Result<Layout, SourceError> {
    let ls = lines(text);
    let key = Regex::new(r"^sources\s*:(.*)$").unwrap();
    let Some(k) = ls.iter().position(|l| key.is_match(l.text)) else {
        return Ok(Layout { key_line: None, indent: 2, items: Vec::new() });
    };
    let after = key.captures(ls[k].text).unwrap()[1].to_string();
    let after = after.split(" #").next().unwrap_or_default().trim();
    let key_line = Some((ls[k].start, ls[k].end));
    if after == "[]" {
        return Ok(Layout { key_line, indent: 2, items: Vec::new() });
    }
    if !after.is_empty() {
        return err("The discovery config's sources: list isn't written one item per line; edit it by hand");
    }
    let Some(first) = ls[k + 1..].iter().find(|l| !is_trivia(l.text)) else {
        return Ok(Layout { key_line, indent: 2, items: Vec::new() });
    };
    let indent = indent_of(first.text);
    if !is_item(first.text, indent) {
        return Ok(Layout { key_line, indent: 2, items: Vec::new() });
    }
    let mut items = Vec::new();
    let mut current: Option<Span> = None;
    for l in &ls[k + 1..] {
        if is_trivia(l.text) {
            continue;
        }
        if is_item(l.text, indent) {
            items.extend(current.take());
            current = Some(Span { start: l.start, end: l.end });
        } else if indent_of(l.text) > indent {
            match current.as_mut() {
                Some(span) => span.end = l.end,
                None => break,
            }
        } else {
            break;
        }
    }
    items.extend(current);
    Ok(Layout { key_line, indent, items })
}

/// The layout, checked against what the YAML parser reads: the same number of items,
/// each the source it's said to be. Anything else is a file this can't edit safely.
fn checked_layout(text: &str) -> Result<(Layout, Vec<Value>), SourceError> {
    let items = parse(text)?;
    let layout = layout(text)?;
    let agrees = layout.items.len() == items.len()
        && layout.items.iter().zip(&items).all(|(span, item)| {
            parse_item(&text[span.start..span.end], layout.indent).is_some_and(|parsed| parsed == *item)
        });
    if !agrees {
        return err("The discovery config's sources: list is written in a way the app can't edit safely; edit it by hand");
    }
    Ok((layout, items))
}

/// One item's text, parsed on its own.
fn parse_item(text: &str, indent: usize) -> Option<Value> {
    let dedented: String = text
        .split_inclusive('\n')
        .map(|l| if l.len() >= indent && l[..indent].trim().is_empty() { &l[indent..] } else { l.trim_start_matches(' ') })
        .collect();
    match serde_yaml_ng::from_str::<Value>(&dedented).ok()? {
        Value::Sequence(mut items) if items.len() == 1 => items.pop(),
        _ => None,
    }
}

// --- Writing a source --------------------------------------------------------------

/// A YAML scalar: plain when it can't be read as anything but this string, else
/// double-quoted.
fn scalar(s: &str) -> String {
    let plain = Regex::new(r"^[A-Za-z/][A-Za-z0-9_./@+-]*$").unwrap();
    let reserved = ["true", "false", "yes", "no", "on", "off", "null", "y", "n"];
    if plain.is_match(s) && !reserved.contains(&s.to_lowercase().as_str()) {
        s.to_string()
    } else {
        serde_json::to_string(s).unwrap()
    }
}

/// A value in flow style, for a field's value or a config's setting.
fn flow(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => scalar(s),
        Value::Sequence(items) => format!("[{}]", items.iter().map(flow).collect::<Vec<_>>().join(", ")),
        Value::Mapping(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", flow(k), flow(v))).collect::<Vec<_>>().join(", ")
        ),
        Value::Tagged(t) => flow(&t.value),
    }
}

/// A source as the YAML of one `sources:` item, its `-` at column `indent`.
fn render(item: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let mut out = format!("{pad}- name: {}\n{pad}  vendor: {}\n", scalar(str_of(item, "name")), scalar(str_of(item, "vendor")));
    let fields = item.get("fields").and_then(Value::as_sequence).cloned().unwrap_or_default();
    if fields.is_empty() {
        out.push_str(&format!("{pad}  fields: []\n"));
    } else {
        out.push_str(&format!("{pad}  fields:\n"));
        for f in &fields {
            out.push_str(&format!("{pad}    - {}\n", flow(f)));
        }
    }
    out.push_str(&format!("{pad}  configs:\n"));
    for config in item.get("configs").and_then(Value::as_sequence).into_iter().flatten() {
        let Some(map) = config.as_mapping() else {
            out.push_str(&format!("{pad}    - {}\n", flow(config)));
            continue;
        };
        for (i, (k, v)) in map.iter().enumerate() {
            let lead = if i == 0 { "- " } else { "  " };
            out.push_str(&format!("{pad}    {lead}{}: {}\n", flow(k), flow(v)));
        }
    }
    out
}

fn mapping(pairs: Vec<(&str, Value)>) -> Value {
    Value::Mapping(pairs.into_iter().map(|(k, v)| (Value::String(k.into()), v)).collect())
}

fn field(key: &str, value: Value) -> Value {
    mapping(vec![("key", Value::String(key.into())), ("value", value)])
}

/// (store key, value) pairs, stored once an edit has been checked.
type SecretsToStore = Vec<(String, String)>;

/// `buildSource`: the item's fields from the draft and the item it replaces, storing each
/// typed secret. Returns the fields and the secrets to store (stored by the caller once
/// everything has been checked).
fn build_fields(
    draft: &SourceDraft,
    before: Option<&Value>,
    secret: &[&str],
) -> Result<(Vec<Value>, SecretsToStore, Vec<String>), SourceError> {
    let before: Vec<(String, Value)> = before
        .and_then(|b| b.get("fields"))
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .map(|f| (str_of(f, "key").to_string(), f.get("value").cloned().unwrap_or(Value::Null)))
        .collect();
    let before_of = |key: &str| before.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let mut keys: Vec<String> = before.iter().map(|(k, _)| k.clone()).collect();
    for key in draft.fields.keys().chain(draft.secrets.keys()) {
        if !keys.contains(key) {
            keys.push(key.clone());
        }
    }
    let key_re = key_re();
    let mut fields = Vec::new();
    let mut store = Vec::new();
    let mut dropped = Vec::new();
    for key in keys {
        if !key_re.is_match(&key) {
            return err(format!("{key} isn't a field name"));
        }
        let is_secret = secret.contains(&key.as_str());
        let given = if is_secret { draft.secrets.get(&key) } else { draft.fields.get(&key) };
        if given.is_some_and(|v| v.len() > MAX_VALUE) {
            return err(format!("{key} is too long"));
        }
        let typed = given.is_some_and(|v| !v.trim().is_empty());
        let prior = before_of(&key).filter(|v| !matches!(v, Value::Null) && v.as_str() != Some(""));
        if is_secret {
            if typed {
                let store_key = secret_key(&draft.name, &key);
                store.push((store_key.clone(), given.unwrap().clone()));
                fields.push(field(&key, mapping(vec![("secret", Value::String(store_key))])));
            } else if draft.clear_secrets.contains(&key) {
                if let Some(stored) = prior.as_ref().and_then(|p| p.get("secret")).and_then(Value::as_str) {
                    dropped.push(stored.to_string());
                }
            } else if let Some(prior) = prior {
                fields.push(field(&key, prior));
            }
            continue;
        }
        if typed {
            let value = given.unwrap().trim();
            if value.contains("${") {
                // The reference the file has, as it was shown: kept, not typed.
                if let Some(Value::String(p)) = &prior
                    && env_ref(p) && p.trim() == value {
                        fields.push(field(&key, Value::String(p.clone())));
                        continue;
                    }
                return err(format!("{key}: Deckard would read \"${{\" as an environment variable; remove it"));
            }
            fields.push(field(&key, Value::String(value.to_string())));
        } else if given.is_none()
            && let Some(prior) = before_of(&key) {
                fields.push(field(&key, prior));
            }
    }
    Ok((fields, store, dropped))
}

fn default_config() -> Value {
    mapping(vec![
        ("name", Value::String("default".into())),
        ("query", Value::String(String::new())),
        ("query_language", Value::String("none".into())),
        ("lookback_window_seconds", Value::Number(86400.into())),
    ])
}

fn check_draft(draft: &SourceDraft) -> Result<&'static [&'static str], SourceError> {
    if !name_re().is_match(&draft.name) {
        return err("A source's name is letters, digits, dots, dashes and underscores, starting with a letter or digit");
    }
    if draft.vendor.is_empty() {
        return err("Pick what kind of source this is");
    }
    match sensitive(&draft.vendor) {
        Some(secret) => Ok(secret),
        None => err(format!("Deckard can't scan {} sources", draft.vendor)),
    }
}

/// Write the file whole, through a temporary file beside it, so the scheduler never reads
/// half of it.
pub(crate) fn write(path: &Path, text: &str) -> Result<(), SourceError> {
    let tmp = path.with_extension(format!("yaml.{}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, text).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, meta.permissions());
        }
        std::fs::rename(&tmp, path)
    });
    result.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        SourceError(format!("Can't write {} ({e})", path.display()))
    })
}

fn store_secrets(secrets: &dyn SecretStore, values: &[(String, String)]) -> Result<(), SourceError> {
    for (key, value) in values {
        secrets.set(key, value).map_err(|e| SourceError(format!("Can't store the secret {key}: {}", e.0)))?;
    }
    Ok(())
}

fn find(items: &[Value], source_id: &str) -> Result<usize, SourceError> {
    items
        .iter()
        .position(|item| config::source_id(str_of(item, "vendor"), str_of(item, "name")) == source_id)
        .ok_or_else(|| SourceError(format!("The discovery config has no source with id {source_id}")))
}

/// Add a source, with one default config. Returns its id.
pub fn add(config_path: &Path, draft: &SourceDraft, secrets: &dyn SecretStore) -> Result<String, SourceError> {
    set_current_config(config_path);
    let secret = check_draft(draft)?;
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let text = read(config_path)?;
    let (layout, items) = checked_layout(&text)?;
    if items.iter().any(|i| str_of(i, "name") == draft.name) {
        return err(format!("A source named {} already exists", draft.name));
    }
    let (fields, store, _) = build_fields(draft, None, secret)?;
    let item = mapping(vec![
        ("name", Value::String(draft.name.clone())),
        ("vendor", Value::String(draft.vendor.clone())),
        ("fields", Value::Sequence(fields)),
        ("configs", Value::Sequence(vec![default_config()])),
    ]);
    let new_text = match (layout.items.last(), layout.key_line) {
        (Some(last), _) => {
            let mut before = text[..last.end].to_string();
            if !before.ends_with('\n') {
                before.push('\n');
            }
            format!("{before}\n{}{}", render(&item, layout.indent), &text[last.end..])
        }
        // An empty list: the first source. The engine needs one; the app starts with none.
        (None, Some((start, end))) => format!("{}sources:\n{}{}", &text[..start], render(&item, 2), &text[end..]),
        (None, None) => {
            let mut head = text.clone();
            if !head.is_empty() && !head.ends_with('\n') {
                head.push('\n');
            }
            format!("{head}sources:\n{}", render(&item, 2))
        }
    };
    verify(&new_text, Some(&item))?;
    store_secrets(secrets, &store)?;
    write(config_path, &new_text)?;
    Ok(config::source_id(&draft.vendor, &draft.name))
}

/// The new text parses, and holds the item as it was meant.
fn verify(text: &str, item: Option<&Value>) -> Result<(), SourceError> {
    let items = parse(text).map_err(|_| SourceError("The edit would leave the config unreadable; nothing was written".into()))?;
    if let Some(item) = item
        && !items.iter().any(|i| i == item) {
            return err("The edit would not read back as written; nothing was written");
        }
    Ok(())
}

/// Replace a source's fields. Its name and vendor can't change (its id is minted from
/// them); its configs are kept.
pub fn update(config_path: &Path, source_id: &str, draft: &SourceDraft, secrets: &dyn SecretStore) -> Result<(), SourceError> {
    set_current_config(config_path);
    let secret = check_draft(draft)?;
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let text = read(config_path)?;
    let (layout, items) = checked_layout(&text)?;
    let index = find(&items, source_id)?;
    let existing = &items[index];
    if str_of(existing, "name") != draft.name || str_of(existing, "vendor") != draft.vendor {
        return err("A source's name and kind can't change: Deckard identifies it by them. Add a new source instead");
    }
    let (fields, store, dropped) = build_fields(draft, Some(existing), secret)?;
    let mut item = existing.clone();
    if let Some(map) = item.as_mapping_mut() {
        map.insert(Value::String("fields".into()), Value::Sequence(fields));
        if !map.get("configs").and_then(Value::as_sequence).is_some_and(|c| !c.is_empty()) {
            map.insert(Value::String("configs".into()), Value::Sequence(vec![default_config()]));
        }
    }
    let span = layout.items[index];
    let new_text = format!("{}{}{}", &text[..span.start], render(&item, layout.indent), &text[span.end..]);
    verify(&new_text, Some(&item))?;
    store_secrets(secrets, &store)?;
    write(config_path, &new_text)?;
    // After the file stops referring to them. A key that can't be deleted is only left
    // unused, so it doesn't fail the update.
    for key in dropped {
        let _ = secrets.delete(&key);
    }
    Ok(())
}

/// Remove a source, the comment lines directly above it, and the secrets stored for it.
pub fn remove(config_path: &Path, source_id: &str, secrets: &dyn SecretStore) -> Result<(), SourceError> {
    set_current_config(config_path);
    let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let text = read(config_path)?;
    let (layout, items) = checked_layout(&text)?;
    let index = find(&items, source_id)?;
    let item = &items[index];
    let span = layout.items[index];
    // The comment lines right above it describe it, so they go with it.
    let mut start = span.start;
    loop {
        if start == 0 {
            break;
        }
        let prev_start = text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        let line = &text[prev_start..start - 1];
        if !(line.trim_start().starts_with('#') && indent_of(line) == layout.indent) {
            break;
        }
        start = prev_start;
    }
    // And one blank line, so the sources around it stay spaced as they were.
    let mut end = span.end;
    if text[end..].starts_with('\n') {
        end += 1;
    } else if start > 1 && &text[start - 2..start] == "\n\n" {
        start -= 1;
    }
    let mut new_text = format!("{}{}", &text[..start], &text[end..]);
    if items.len() == 1 {
        // The last source: the list is left empty, as `sources: []`.
        if let Some((key_start, key_end)) = layout.key_line {
            let removed = end - start;
            let key_end_now = if key_end <= start { key_end } else { key_end - removed };
            new_text = format!("{}sources: []\n{}", &new_text[..key_start], &new_text[key_end_now..]);
        }
    }
    verify(&new_text, None)?;
    if !parse(&new_text)?.iter().all(|i| i != item) {
        return err("The edit would not read back as written; nothing was written");
    }
    write(config_path, &new_text)?;
    // The secrets this app stored for it, and no others.
    let name = str_of(item, "name");
    for f in item.get("fields").and_then(Value::as_sequence).into_iter().flatten() {
        if let Some(key) = f.get("value").and_then(|v| v.get("secret")).and_then(Value::as_str)
            && key == secret_key(name, str_of(f, "key"))
                && let Err(e) = secrets.delete(key) {
                    log::warn!("could not delete the stored secret {key}: {}", e.0);
                }
    }
    Ok(())
}

// --- Test Connection ---------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct TestOptions {
    /// Test this config of the source rather than its first.
    pub config_name: Option<String>,
    /// Run a test with no credentials as this machine's own cloud login even when no
    /// source is configured that way. `test` sets it when the process has opted in
    /// (`ambient::allow_own_identity`).
    pub allow_own_identity: bool,
    /// The config file to find `existing_source_id` in; default the scheduler's.
    pub config_path: Option<PathBuf>,
}

/// Test Connection with the values given, as the engine's `try_source` does. Blocking.
pub fn test(draft: &SourceDraft, existing_source_id: Option<&str>, secrets: &dyn SecretStore) -> TestResult {
    let options = TestOptions { allow_own_identity: ambient::own_identity_allowed(), ..Default::default() };
    test_with(draft, existing_source_id, secrets, &options)
}

fn failed(category: &str, message: impl Into<String>) -> TestResult {
    let mut message = message.into();
    if message.chars().count() > MAX_ERROR_MESSAGE_LENGTH {
        message = message.chars().take(MAX_ERROR_MESSAGE_LENGTH - 1).collect::<String>() + "…";
    }
    TestResult { ok: false, message, category: Some(category.into()), ..Default::default() }
}

/// `test`, with the options spelled out.
pub fn test_with(
    draft: &SourceDraft,
    existing_source_id: Option<&str>,
    secrets: &dyn SecretStore,
    options: &TestOptions,
) -> TestResult {
    if registry::get().is_none() {
        return failed("internal", registry::NOT_REGISTERED);
    }
    match prepare(draft, existing_source_id, secrets, options) {
        Ok(scan) => preview(&scan),
        Err(e) => failed("configuration", e.0),
    }
}

/// The scan a test runs: the draft's values, with a configured source's where asked.
fn prepare(
    draft: &SourceDraft,
    existing_source_id: Option<&str>,
    secrets: &dyn SecretStore,
    options: &TestOptions,
) -> Result<Scan, SourceError> {
    let Some(secret_keys) = sensitive(&draft.vendor) else {
        return err(format!("No discovery connector is registered for vendor '{}' on this engine.", draft.vendor));
    };
    let path = options.config_path.clone().or_else(current_config);
    let configured: Vec<Scan> = match &path {
        Some(path) => match config::load_with(path, &registry::sensitive_fields, Some(secrets)) {
            Ok(Some(config)) => config.scans,
            Ok(None) => Vec::new(),
            Err(e) if existing_source_id.is_some() => return err(e.to_string()),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    // Plain values: the draft's fields, then its typed secrets.
    let mut fields: Vec<(String, Option<String>)> = Vec::new();
    for (key, value) in &draft.fields {
        if value.contains("${") {
            return err(format!("{key}: a test takes values, not references"));
        }
        fields.push((key.clone(), Some(value.clone())));
    }
    for (key, value) in &draft.secrets {
        fields.push((key.clone(), Some(value.clone())));
    }
    let mut configs = vec![default_config()];
    if let Some(id) = existing_source_id {
        let kept = configured
            .iter()
            .find(|s| s.source_id == id && s.vendor == draft.vendor)
            .ok_or_else(|| SourceError(format!("No configured {} source has id {id}", draft.vendor)))?
            .clone();
        let mut kept = kept;
        kept.credentials.retain(|k, _| !draft.clear_secrets.contains(k));
        // A field the draft leaves out is null: the configured value.
        for key in kept.source_fields.keys() {
            if !draft.fields.contains_key(key) {
                fields.push((key.clone(), None));
            }
        }
        fields = keep(&draft.vendor, fields, &kept, secret_keys)?;
        configs = configured
            .iter()
            .filter(|s| s.source_id == id)
            .map(|s| {
                mapping(vec![
                    ("name", Value::String(s.config_name.clone())),
                    ("query", Value::String(s.query.clone())),
                    ("query_language", Value::String(s.query_language.clone())),
                    ("lookback_window_seconds", Value::Number(s.lookback_window_seconds.into())),
                ])
            })
            .collect();
    } else {
        fields.retain(|(_, v)| v.as_deref().is_some_and(|v| !v.is_empty()));
    }
    let raw = mapping(vec![
        ("name", Value::String(draft.name.clone())),
        ("vendor", Value::String(draft.vendor.clone())),
        (
            "fields",
            Value::Sequence(
                fields.into_iter().map(|(k, v)| field(&k, Value::String(v.unwrap_or_default().trim().to_string()))).collect(),
            ),
        ),
        ("configs", Value::Sequence(configs)),
    ]);
    let mut scans = config::source_from_values(&raw, &registry::sensitive_fields).map_err(SourceError)?;
    if let Some(name) = &options.config_name {
        scans.retain(|s| &s.config_name == name);
        if scans.is_empty() {
            return err(format!("The source has no config '{name}'"));
        }
    }
    let scan = scans.swap_remove(0);
    if !options.allow_own_identity {
        refuse_keyless(&scan, &configured, secret_keys)?;
    }
    Ok(scan)
}

fn filled(v: Option<&str>) -> bool {
    v.is_some_and(|v| !v.trim().is_empty())
}

/// `_keep`: the draft's fields with the configured source's values in its blank secrets
/// and its null fields, or an error if a kept secret would go somewhere that source's
/// doesn't.
fn keep(
    vendor: &str,
    given: Vec<(String, Option<String>)>,
    kept: &Scan,
    secret_keys: &[&str],
) -> Result<Vec<(String, Option<String>)>, SourceError> {
    let mut fields = Vec::new();
    for (key, value) in given {
        let blank = value.as_deref().is_none_or(str::is_empty);
        if secret_keys.contains(&key.as_str()) && blank {
            continue; // filled below
        }
        match value {
            None => {
                if filled(kept.source_fields.get(&key).map(String::as_str)) {
                    fields.push((key.clone(), Some(kept.source_fields[&key].clone())));
                }
            }
            Some(v) if v.is_empty() => {}
            Some(v) => fields.push((key, Some(v))),
        }
    }
    let given: Vec<String> = fields.iter().map(|(k, _)| k.clone()).collect();
    let taken: Vec<String> = kept
        .credentials
        .iter()
        .filter(|(k, v)| !given.contains(k) && filled(Some(v)))
        .map(|(k, _)| k.clone())
        .collect();
    if !taken.is_empty() {
        let now: BTreeMap<&str, &str> = fields
            .iter()
            .filter(|(k, _)| !secret_keys.contains(&k.as_str()))
            .map(|(k, v)| (k.as_str(), v.as_deref().unwrap_or_default()))
            .collect();
        let all: Vec<&str> = now.keys().copied().chain(kept.source_fields.keys().map(String::as_str)).collect();
        let deciding: Vec<&str> = secret_destination_fields(vendor).map(|d| d.to_vec()).unwrap_or(all);
        let mut changed: Vec<&str> = deciding
            .into_iter()
            .filter(|k| now.get(k).map(|v| v.trim()).unwrap_or_default() != kept.source_fields.get(*k).map(|v| v.trim()).unwrap_or_default())
            .collect();
        changed.sort();
        changed.dedup();
        if !changed.is_empty() {
            let taken = taken.join(", ");
            return err(format!("{} changed, so the configured {taken} is not sent to it: enter {taken} again", changed.join(", ")));
        }
    }
    Ok(fields.into_iter().chain(taken.into_iter().map(|k| (k.clone(), Some(kept.credentials[&k].clone())))).collect())
}

fn settings(fields: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    fields.iter().filter(|(_, v)| filled(Some(v))).map(|(k, v)| (k.clone(), v.trim().to_string())).collect()
}

/// `_refuse_keyless`.
fn refuse_keyless(scan: &Scan, configured: &[Scan], secret_keys: &[&str]) -> Result<(), SourceError> {
    if secret_keys.is_empty() || scan.credentials.values().any(|v| filled(Some(v))) {
        return Ok(());
    }
    let mine = settings(&scan.source_fields);
    if configured.iter().any(|c| {
        c.vendor == scan.vendor && !c.credentials.values().any(|v| filled(Some(v))) && settings(&c.source_fields) == mine
    }) {
        return Ok(());
    }
    let mut keys = secret_keys.to_vec();
    keys.sort();
    err(format!(
        "This source has none of {}, so it would run as this engine's own identity, which a test may use only for a source \
         configured that way already. Enter its credentials to test it, or save it and use Scan now",
        keys.join(", ")
    ))
}

/// The test's sink: keeps the first agents, redacted, and stops the scan at the limit.
struct Preview {
    rows: Vec<Json>,
    truncated: bool,
    secrets: Vec<String>,
}

impl Sink for Preview {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        for event in events {
            // A row per agent; an MCP server is not one.
            let Some(agent) = event.get("agent") else { continue };
            if self.rows.len() >= PREVIEW_LIMIT {
                self.truncated = true;
                break;
            }
            let secrets: Vec<&str> = self.secrets.iter().map(String::as_str).collect();
            self.rows.push(redact_json(agent, &secrets));
        }
        if self.rows.len() >= PREVIEW_LIMIT {
            self.truncated = true;
        }
        Ok(())
    }
}

fn redact_json(v: &Json, secrets: &[&str]) -> Json {
    match v {
        Json::String(s) => Json::String(crate::scan::redact(s, secrets)),
        Json::Array(items) => Json::Array(items.iter().map(|i| redact_json(i, secrets)).collect()),
        Json::Object(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), redact_json(v, secrets))).collect()),
        other => other.clone(),
    }
}

/// `preview_source`: the connector run against the given values, bounded by the row
/// limit and the deadline, with nothing published anywhere.
fn preview(scan: &Scan) -> TestResult {
    let Some(connectors) = registry::get() else { return failed("internal", registry::NOT_REGISTERED) };
    let secrets: Vec<String> = scan.credentials.values().cloned().collect();
    let shared = std::sync::Arc::new(Mutex::new(Preview { rows: Vec::new(), truncated: false, secrets: secrets.clone() }));
    struct Shared(std::sync::Arc<Mutex<Preview>>);
    impl Sink for Shared {
        fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).publish(events)
        }
    }
    let deadline = Instant::now() + PREVIEW_DEADLINE;
    let past_deadline = std::sync::atomic::AtomicBool::new(false);
    let full = || shared.lock().unwrap_or_else(|e| e.into_inner()).truncated;
    let stop = || {
        if Instant::now() >= deadline {
            past_deadline.store(true, std::sync::atomic::Ordering::SeqCst);
            return true;
        }
        full()
    };
    let mut sink = Shared(shared.clone());
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| connectors.run(scan, &mut sink, false, &stop)));
    let (rows, limit_reached) = {
        let preview = shared.lock().unwrap_or_else(|e| e.into_inner());
        (preview.rows.clone(), preview.truncated)
    };
    let truncated = limit_reached || past_deadline.load(std::sync::atomic::Ordering::SeqCst);
    let Ok(payload) = payload else {
        return failed("internal", "The engine could not complete the test: the connector stopped unexpectedly");
    };
    let code = payload["error_code"].as_str().unwrap_or_default();
    let found = |n: usize| {
        format!(
            "Connected to {}: {n}{} agent(s) found{}",
            scan.vendor,
            if truncated { "+" } else { "" },
            if truncated { format!(", the first {} shown", rows.len()) } else { String::new() }
        )
    };
    if payload["succeeded"] == true || code == "cancelled" && limit_reached {
        return TestResult { ok: true, message: found(rows.len()), rows, truncated, ..Default::default() };
    }
    if code == "cancelled" {
        if rows.is_empty() {
            return failed(
                "timeout",
                format!(
                    "No rows arrived within the {}s test deadline; the source may still be searching. Narrow the source \
                     config's query or lookback window and test again.",
                    PREVIEW_DEADLINE.as_secs()
                ),
            );
        }
        return TestResult { ok: true, message: found(rows.len()), rows, truncated: true, ..Default::default() };
    }
    let category = match code {
        "not_configured" => "configuration",
        "authentication_failed" => "authentication",
        "permission_denied" => "authorization",
        "publication_failed" => "internal",
        _ => "vendor_error",
    };
    let message = payload["error"].as_str().unwrap_or("The test failed").to_string();
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut result = failed(category, crate::scan::redact(&message, &refs));
    result.vendor_status_code = match code {
        "authentication_failed" => Some(401),
        "permission_denied" => Some(403),
        _ => None,
    };
    result.rows = rows;
    result.truncated = truncated;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    const FILE: &str = "# My config\nversion: 1\nschedule:\n  interval: 1h # hourly\n\nsources:\n  # This machine.\n  - name: \
                        this-machine\n    vendor: local\n    fields:\n      - {key: inventory_dir, value: /data/scan}\n    \
                        configs:\n      - name: default\n        query: \"\"\n        query_language: none\n        \
                        lookback_window_seconds: 604800\n\n  # Prod AWS.\n  - name: prod\n    vendor: aws_bedrock\n    \
                        fields:\n      - key: regions\n        value: us-east-1\n      - {key: role_arn, value: \
                        '${ROLE}'}\n      - {key: secret_access_key, value: {file: k.txt}}\n    configs:\n      - {name: \
                        default, query: '', query_language: none, lookback_window_seconds: 86400}\n\nemit_scan_outcomes: \
                        true # keep\n";

    fn setup(text: &str) -> (PathBuf, MemorySecrets) {
        registry::register_for_tests();
        let dir = crate::config::tests::tempdir();
        let path = dir.join("discovery.yaml");
        std::fs::write(&path, text).unwrap();
        (path, MemorySecrets::default())
    }

    fn draft(name: &str, vendor: &str, fields: &[(&str, &str)], secrets: &[(&str, &str)]) -> SourceDraft {
        SourceDraft {
            name: name.into(),
            vendor: vendor.into(),
            fields: fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            secrets: secrets.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn switching_to_my_login_drops_the_stored_keys_from_the_file_and_the_store() {
        let (path, store) = setup(FILE);
        let d = draft("dev", "aws_bedrock", &[("regions", "us-west-2")], &[("access_key_id", "AKIA1"), ("secret_access_key", "s3")]);
        let id = add(&path, &d, &store).unwrap();
        assert_eq!(store.get("dev.secret_access_key").unwrap().as_deref(), Some("s3"));
        // Without clear_secrets, a blank secret keeps the stored one, as before.
        update(&path, &id, &draft("dev", "aws_bedrock", &[], &[]), &store).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("{secret: dev.secret_access_key}"));
        let mut mine = draft("dev", "aws_bedrock", &[], &[]);
        mine.clear_secrets = ["access_key_id", "secret_access_key"].into_iter().map(String::from).collect();
        update(&path, &id, &mine, &store).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("dev.secret_access_key") && !text.contains("dev.access_key_id"), "{text}");
        assert!(text.contains("value: us-west-2"), "{text}");
        assert_eq!(store.get("dev.secret_access_key").unwrap(), None);
        assert_eq!(store.get("dev.access_key_id").unwrap(), None);
    }

    #[test]
    fn list_shows_fields_and_which_secrets_are_set_never_their_values() {
        let (path, _) = setup(FILE);
        let sources = list(&path).unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].fields["regions"], "us-east-1");
        assert_eq!(sources[1].fields["role_arn"], "${ROLE}");
        assert_eq!(sources[1].secrets.get("secret_access_key").map(String::as_str), Some(""));
        assert!(!sources[1].secrets.contains_key("access_key_id"));
    }

    #[test]
    fn add_goes_after_the_last_source_and_keeps_every_other_byte() {
        let (path, store) = setup(FILE);
        let d = draft("dev", "aws_bedrock", &[("regions", "us-west-2, eu-west-1")], &[("access_key_id", "AKIA1"), ("secret_access_key", "s3")]);
        let id = add(&path, &d, &store).unwrap();
        assert_eq!(id, config::source_id("aws_bedrock", "dev"));
        let text = std::fs::read_to_string(&path).unwrap();
        let (head, tail) = FILE.split_at(FILE.find("\nemit_scan_outcomes").unwrap());
        assert!(text.starts_with(head), "{text}");
        assert!(text.ends_with(tail), "{text}");
        assert!(text.contains("  - name: dev\n    vendor: aws_bedrock\n    fields:\n      - {key: regions, value: \"us-west-2, eu-west-1\"}\n      - {key: access_key_id, value: {secret: dev.access_key_id}}\n"), "{text}");
        assert!(!text.contains("AKIA1") && !text.contains("s3\""));
        assert_eq!(store.get("dev.secret_access_key").unwrap().as_deref(), Some("s3"));
        // A duplicate name is refused, and a typed reference too.
        assert!(add(&path, &d, &store).is_err());
        let bad = draft("x", "aws_bedrock", &[("regions", "${HOME}")], &[]);
        assert!(add(&path, &bad, &store).unwrap_err().0.contains("environment variable"));
        // The result loads.
        std::fs::write(path.parent().unwrap().join("k.txt"), "x").unwrap();
        // SAFETY: every test that sets ROLE sets it to this.
        unsafe { std::env::set_var("ROLE", "arn:aws:iam::1:role/r") };
        let config = config::load_with(&path, &registry::sensitive_fields, Some(&store)).unwrap().unwrap();
        assert_eq!(config.scans.len(), 3);
        assert_eq!(config.scans[2].credentials["access_key_id"], "AKIA1");
    }

    #[test]
    fn update_replaces_only_the_source_and_keeps_blank_secrets_and_references() {
        let (path, store) = setup(FILE);
        let id = config::source_id("aws_bedrock", "prod");
        let d = draft("prod", "aws_bedrock", &[("regions", "us-east-2"), ("role_arn", "${ROLE}")], &[("secret_access_key", "")]);
        update(&path, &id, &d, &store).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("  # Prod AWS.\n  - name: prod\n    vendor: aws_bedrock\n    fields:\n      - {key: regions, value: us-east-2}\n      - {key: role_arn, value: \"${ROLE}\"}\n      - {key: secret_access_key, value: {file: k.txt}}\n    configs:\n      - name: default\n"), "{text}");
        assert!(text.starts_with(&FILE[..FILE.find("  # Prod AWS.").unwrap()]));
        assert!(text.ends_with("\nemit_scan_outcomes: true # keep\n"));
        // Name and vendor are its identity.
        let renamed = draft("prod2", "aws_bedrock", &[], &[]);
        assert!(update(&path, &id, &renamed, &store).is_err());
        // A key given as "" is removed; one left out is kept.
        let d = draft("prod", "aws_bedrock", &[("role_arn", "")], &[("secret_access_key", "new")]);
        update(&path, &id, &d, &store).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("role_arn") && text.contains("value: us-east-2"));
        assert!(text.contains("{key: secret_access_key, value: {secret: prod.secret_access_key}}"));
    }

    #[test]
    fn remove_takes_its_comment_and_secrets_and_the_last_leaves_an_empty_list() {
        let (path, store) = setup(FILE);
        let d = draft("dev", "aws_bedrock", &[("regions", "us-west-2")], &[("secret_access_key", "s3")]);
        add(&path, &d, &store).unwrap();
        remove(&path, &config::source_id("aws_bedrock", "dev"), &store).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
        assert!(store.get("dev.secret_access_key").unwrap().is_none());
        remove(&path, &config::source_id("aws_bedrock", "prod"), &store).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("Prod AWS") && text.contains("# This machine.\n  - name: this-machine"), "{text}");
        remove(&path, &config::source_id("local", "this-machine"), &store).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nsources: []\n") && text.ends_with("emit_scan_outcomes: true # keep\n"), "{text}");
        // And the first source goes into the empty list.
        add(&path, &draft("m", "local", &[("inventory_dir", "/x")], &[]), &store).unwrap();
        let config = config::load_with(&path, &registry::sensitive_fields, None).unwrap().unwrap();
        assert_eq!(config.scans.len(), 1);
    }

    #[test]
    fn a_test_previews_twenty_rows_and_redacts_the_credentials() {
        let (path, store) = setup(FILE);
        let options = TestOptions { config_path: Some(path.clone()), ..Default::default() };
        let d = draft("t", "aws_bedrock", &[("regions", "us-east-1")], &[("access_key_id", "AKIA"), ("secret_access_key", "topsecret")]);
        let result = test_with(&d, None, &store, &options);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.rows.len(), PREVIEW_LIMIT);
        assert!(result.truncated);
        assert_eq!(result.rows[0]["note"], "[redacted]");
        let d = draft("t", "aws_bedrock", &[("regions", "us-east-1")], &[("secret_access_key", "wrong")]);
        let result = test_with(&d, None, &store, &options);
        assert!(!result.ok);
        assert_eq!(result.category.as_deref(), Some("authentication"));
        assert_eq!(result.message, "BedrockError: denied for key [redacted]");
    }

    #[test]
    fn a_keyless_test_is_refused_unless_configured_so_or_opted_in() {
        let (path, store) = setup(FILE);
        let options = TestOptions { config_path: Some(path.clone()), ..Default::default() };
        let d = draft("t", "aws_bedrock", &[("regions", "us-west-2")], &[]);
        let result = test_with(&d, None, &store, &options);
        assert!(!result.ok);
        assert!(result.message.starts_with("This source has none of access_key_id, secret_access_key"), "{}", result.message);
        let allowed = TestOptions { allow_own_identity: true, ..options.clone() };
        assert!(test_with(&d, None, &store, &allowed).ok);
    }

    #[test]
    fn a_test_of_a_configured_source_keeps_its_secrets_where_they_were_sent() {
        let (path, store) = setup(FILE);
        let dir = path.parent().unwrap();
        std::fs::write(dir.join("k.txt"), "wrong\n").unwrap();
        // SAFETY: tests that read ROLE run in this one test.
        unsafe { std::env::set_var("ROLE", "arn:aws:iam::1:role/r") };
        let options = TestOptions { config_path: Some(path.clone()), ..Default::default() };
        let id = config::source_id("aws_bedrock", "prod");
        // The stored secret is used (and is the wrong one).
        let d = draft("prod", "aws_bedrock", &[], &[]);
        let result = test_with(&d, Some(&id), &store, &options);
        assert_eq!(result.category.as_deref(), Some("authentication"), "{result:?}");
        assert!(!result.message.contains("wrong"));
        // aws_bedrock's secrets go to fixed endpoints, so a changed region keeps them.
        let d = draft("prod", "aws_bedrock", &[("regions", "eu-west-1")], &[]);
        assert_eq!(test_with(&d, Some(&id), &store, &options).category.as_deref(), Some("authentication"));
        assert!(!test_with(&d, Some("nope"), &store, &options).ok);
    }

    #[test]
    fn source_types_are_the_registered_vendors_forms() {
        registry::register_for_tests();
        let types = source_types();
        let vendors: Vec<&str> = types.iter().map(|t| t.vendor.as_str()).collect();
        assert_eq!(vendors, ["aws_bedrock", "local", "gcp_vertex"]);
        let vertex = &types[2];
        assert!(vertex.ambient_credentials);
        let key = vertex.fields.iter().find(|f| f.key == "service_account_key").unwrap();
        assert!(matches!(key.kind, FieldKind::Secret) && !key.required);
        let regions = types[0].fields.iter().find(|f| f.key == "regions").unwrap();
        assert!(matches!(regions.kind, FieldKind::List) && regions.required);
        assert_eq!(vertex.fields[0].label, "Project ID");
    }
}
