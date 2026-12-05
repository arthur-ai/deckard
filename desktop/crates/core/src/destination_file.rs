//! ADDED FOR THE DESKTOP APP: reading and writing the config's `destination` for the
//! Settings screen, and testing one before it is saved.
//!
//! THE FILE STAYS THE USER'S, as `sources` keeps it: only the top-level `destination:`
//! block is replaced (or added at the end, or taken out for none); every other line stays
//! as it was. The block is written out afresh, so comments inside it are lost.
//!
//! SECRETS GO IN THE SECRET STORE, NEVER IN THE FILE. A secret typed into the form is
//! stored as `destination/<field>`, which no source's `<source>.<field>` can be, and the
//! file says `{secret: destination/<field>}`. One left blank keeps whatever the file has for it,
//! if the type is unchanged. Secrets the new block no longer names are deleted.
//!
//! A DRAFT IS CHECKED AS THE SCHEDULER WILL READ IT, by loading a config holding only
//! the new block, with typed secrets in a store laid over the real one: the same
//! validation, with the engine's messages, and the same `${NAME}`, `{file: ...}` and
//! `{secret: ...}` reading. A test then sends one probe ([`crate::sinks::probe`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_yaml_ng::Value;

use crate::destination::Destination;
use crate::secrets::{SecretError, SecretStore};

/// What the form can choose. A `csv` destination is the engine's too, but not offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    None,
    Elasticsearch,
    SplunkHec,
    Webhook,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::None, Kind::Elasticsearch, Kind::SplunkHec, Kind::Webhook];

    pub fn label(self) -> &'static str {
        match self {
            Kind::None => "None",
            Kind::Elasticsearch => "Elasticsearch",
            Kind::SplunkHec => "Splunk HEC",
            Kind::Webhook => "Webhook",
        }
    }

    pub fn type_name(self) -> Option<&'static str> {
        match self {
            Kind::None => None,
            Kind::Elasticsearch => Some("elasticsearch"),
            Kind::SplunkHec => Some("splunk_hec"),
            Kind::Webhook => Some("webhook"),
        }
    }

    fn of(type_name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.type_name() == Some(type_name))
    }
}

/// One of a kind's fields, as the form shows it.
#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub secret: bool,
    pub required: bool,
    pub help: &'static str,
    /// The choices, when it is picked rather than typed.
    pub options: &'static [&'static str],
}

const fn spec(key: &'static str, label: &'static str, secret: bool, required: bool, help: &'static str) -> FieldSpec {
    FieldSpec { key, label, secret, required, help, options: &[] }
}

/// The webhook's one secret: its `Authorization` header.
pub const AUTHORIZATION: &str = "authorization";

/// The form's fields for a kind, in order.
pub fn fields(kind: Kind) -> Vec<FieldSpec> {
    let mut f = match kind {
        Kind::None => return Vec::new(),
        Kind::Elasticsearch => vec![
            spec("url", "URL", false, true, "The cluster's address, e.g. https://elastic.example.com:9200"),
            spec("api_key", "API key", true, false, "An API key (id:key, or its encoded form); or a username and password below"),
            spec("username", "Username", false, false, ""),
            spec("password", "Password", true, false, ""),
            spec("index", "Index or data stream", false, false, "Defaults to logs-arthur.discovery-default"),
            spec("pipeline", "Ingest pipeline", false, false, ""),
        ],
        Kind::SplunkHec => vec![
            spec("url", "URL", false, true, "The collector's event endpoint, e.g. https://splunk.example.com:8088/services/collector/event"),
            spec("token", "HEC token", true, true, ""),
            spec("index", "Index", false, false, "Defaults to the token's own"),
            spec("source", "Source", false, false, "Defaults to arthur-ml-engine"),
            spec("sourcetype", "Sourcetype", false, false, "Defaults to arthur:discovered_agent"),
        ],
        Kind::Webhook => vec![
            spec("url", "URL", false, true, "Each batch is POSTed here as a JSON array"),
            spec(AUTHORIZATION, "Authorization header", true, false, "Sent as the Authorization header, e.g. Bearer <token>"),
        ],
    };
    f.push(FieldSpec {
        options: &["full", "ca_only", "off"],
        ..spec("tls_verification", "TLS verification", false, false, "full checks the certificate and its host name; ca_only only that ca_certificate issued it")
    });
    f.push(spec("ca_certificate", "CA certificate file", false, false, "A PEM file with the CA that issued the destination's certificate"));
    f
}

/// What the form holds: the kind, its typed values, and its typed secrets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub kind: Kind,
    pub values: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
}

/// The destination the file has, as the form shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Current {
    pub kind: Kind,
    pub values: BTreeMap<String, String>,
    /// Secret fields the file sets; their values are never read back.
    pub secrets_set: BTreeSet<String>,
    /// A destination the form can't edit (`csv`, or one it can't read), by type.
    pub other: Option<String>,
}

/// The key a destination secret is kept under.
pub fn secret_key(field: &str) -> String {
    format!("destination/{field}")
}

fn str_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The `destination` mapping in the file, if it has one.
fn file_destination(text: &str) -> Result<Option<Value>, String> {
    let raw: Value = serde_yaml_ng::from_str(text).map_err(|e| {
        let at = e.location().map(|l| format!(" at line {}", l.line())).unwrap_or_default();
        format!("The discovery config is not valid YAML{at}")
    })?;
    Ok(raw.get("destination").filter(|d| !d.is_null()).cloned())
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("Can't read {} ({e})", path.display()))
}

/// The config's destination, for the form.
pub fn read(config_path: &Path) -> Result<Current, String> {
    let Some(d) = file_destination(&read_text(config_path)?)? else { return Ok(Current::default()) };
    let type_name = d.get("type").and_then(Value::as_str).unwrap_or("unknown");
    let Some(kind) = Kind::of(type_name) else {
        return Ok(Current { other: Some(type_name.to_string()), ..Default::default() });
    };
    let mut current = Current { kind, ..Default::default() };
    for f in fields(kind) {
        let value = if f.key == AUTHORIZATION {
            d.get("headers").and_then(|h| h.as_mapping()).and_then(|h| {
                h.iter().find(|(k, _)| k.as_str().is_some_and(|k| k.eq_ignore_ascii_case("authorization"))).map(|(_, v)| v)
            })
        } else {
            d.get(f.key)
        };
        let Some(value) = value.filter(|v| !v.is_null()) else { continue };
        if f.secret {
            current.secrets_set.insert(f.key.to_string());
        } else if let Some(s) = str_of(value).or_else(|| value.get("file").and_then(Value::as_str).map(str::to_string)) {
            current.values.insert(f.key.to_string(), s);
        }
    }
    Ok(current)
}

/// A YAML double-quoted scalar.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value as YAML flow, for one kept as the file had it.
fn flow(v: &Value) -> String {
    match v {
        Value::Mapping(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", key(k), flow(v))).collect::<Vec<_>>().join(", ")
        ),
        Value::Sequence(items) => format!("[{}]", items.iter().map(flow).collect::<Vec<_>>().join(", ")),
        Value::String(s) => quoted(s),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        Value::Tagged(t) => flow(&t.value),
    }
}

/// A mapping key: bare when it is a plain word, as a person would write it.
fn key(k: &Value) -> String {
    match k.as_str() {
        Some(s) if !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') => {
            s.to_string()
        }
        _ => flow(k),
    }
}

/// The secrets a block names from the store: (key, the value typed for it, if one was).
type Named = Vec<(String, Option<String>)>;

/// The new block's text, and the secrets it names from the store (key, typed value).
fn render(draft: &Draft, before: Option<&Value>) -> Result<(String, Named), String> {
    let Some(type_name) = draft.kind.type_name() else { return Ok((String::new(), Vec::new())) };
    let same_kind = before.and_then(|b| b.get("type")).and_then(Value::as_str) == Some(type_name);
    let before = before.filter(|_| same_kind);
    let prior = |key: &str| -> Option<Value> {
        let b = before?;
        let v = if key == AUTHORIZATION {
            b.get("headers")?.as_mapping()?.iter().find(|(k, _)| k.as_str().is_some_and(|k| k.eq_ignore_ascii_case("authorization")))?.1
        } else {
            b.get(key)?
        };
        (!v.is_null()).then(|| v.clone())
    };
    let mut lines = vec![format!("  type: {type_name}")];
    let mut named = Vec::new();
    let mut headers = Vec::new();
    for f in fields(draft.kind) {
        let typed = if f.secret { draft.secrets.get(f.key) } else { draft.values.get(f.key) }
            .map(|v| v.trim())
            .filter(|v| !v.is_empty());
        let value = match typed {
            Some(v) if f.secret => {
                let key = secret_key(f.key);
                named.push((key.clone(), Some(v.to_string())));
                format!("{{secret: {}}}", quoted(&key))
            }
            Some(v) => {
                if v.contains("${") && prior(f.key).as_ref().and_then(Value::as_str).map(str::trim) != Some(v) {
                    return Err(format!("{}: Deckard would read \"${{\" as an environment variable; remove it", f.label));
                }
                if f.key == "ca_certificate" && !v.contains("-----BEGIN") {
                    format!("{{file: {}}}", quoted(v))
                } else {
                    quoted(v)
                }
            }
            // Blank: a secret keeps what the file has; a setting goes back to its default.
            None if f.secret => match prior(f.key) {
                Some(p) => {
                    if let Some(k) = p.get("secret").and_then(Value::as_str) {
                        named.push((k.to_string(), None));
                    }
                    flow(&p)
                }
                None => continue,
            },
            None => continue,
        };
        if f.key == AUTHORIZATION {
            headers.push(format!("    Authorization: {value}"));
        } else {
            lines.push(format!("  {}: {value}", f.key));
        }
    }
    // A plain-http URL is the user's choice to make; the engine wants it said.
    if draft.values.get("url").is_some_and(|u| u.trim().to_lowercase().starts_with("http://")) {
        lines.push("  allow_insecure_http: true".into());
    }
    // Settings the form doesn't show stay as the file had them.
    for key in ["batch_size", "timeout_seconds"] {
        if let Some(p) = prior(key) {
            lines.push(format!("  {key}: {}", flow(&p)));
        }
    }
    if !headers.is_empty() || before.and_then(|b| b.get("headers")).is_some() {
        // Other headers the file set are kept.
        let others: Vec<String> = before
            .and_then(|b| b.get("headers"))
            .and_then(Value::as_mapping)
            .into_iter()
            .flatten()
            .filter(|(k, _)| !k.as_str().is_some_and(|k| k.eq_ignore_ascii_case("authorization")))
            .map(|(k, v)| format!("    {}: {}", key(k), flow(v)))
            .collect();
        if !headers.is_empty() || !others.is_empty() {
            lines.push("  headers:".into());
            lines.extend(headers);
            lines.extend(others);
        }
    }
    Ok((format!("destination:\n{}\n", lines.join("\n")), named))
}

/// The byte range of the top-level `destination:` block: its line and every indented or
/// blank line after it, but trailing blank lines.
fn block_range(text: &str) -> Option<(usize, usize)> {
    let mut offset = 0;
    let mut start = None;
    let mut end = 0;
    for line in text.split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        match start {
            None if line.starts_with("destination:") || line.starts_with("destination :") => {
                start = Some(at);
                end = offset;
            }
            None => {}
            Some(_) if line.starts_with([' ', '\t']) && !line.trim().is_empty() => end = offset,
            Some(_) if line.trim().is_empty() => {}
            Some(_) => break,
        }
    }
    start.map(|s| (s, end))
}

/// The file's text with its destination block replaced by `block` (empty: taken out).
fn replaced(text: &str, block: &str) -> String {
    match block_range(text) {
        Some((s, e)) => format!("{}{block}{}", &text[..s], &text[e..]),
        None if block.is_empty() => text.to_string(),
        None => {
            let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            format!("{text}{sep}{block}")
        }
    }
}

/// The real store, with the draft's typed secrets laid over it.
struct Overlay<'a> {
    typed: BTreeMap<String, String>,
    store: &'a dyn SecretStore,
}

impl SecretStore for Overlay<'_> {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        match self.typed.get(key) {
            Some(v) => Ok(Some(v.clone())),
            None => self.store.get(key),
        }
    }
    fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
        Err(SecretError("read-only".into()))
    }
    fn delete(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError("read-only".into()))
    }
}

/// The new block, checked as the scheduler would read it, and the destination it reads.
fn checked(config_path: &Path, draft: &Draft, secrets: &dyn SecretStore) -> Result<(String, Named, Option<Destination>), String> {
    let text = read_text(config_path)?;
    let before = file_destination(&text)?;
    let (block, named) = render(draft, before.as_ref())?;
    if block.is_empty() {
        return Ok((block, named, None));
    }
    let dir = config_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let probe: PathBuf = dir.join(format!(".destination-check.{}.yaml", std::process::id()));
    std::fs::write(&probe, format!("version: 1\nschedule:\n  interval: 1h\n{block}")).map_err(|e| format!("Can't write {} ({e})", probe.display()))?;
    let overlay = Overlay { typed: named.iter().filter_map(|(k, v)| Some((k.clone(), v.clone()?))).collect(), store: secrets };
    let loaded = crate::config::load_with(&probe, &|_: &str| None, Some(&overlay));
    let _ = std::fs::remove_file(&probe);
    let destination = match loaded {
        Ok(Some(c)) => c.destination,
        Ok(None) => None,
        // The check file's name means nothing to the user: say what was checked.
        Err(e) => {
            let e = e.to_string();
            let detail = e.split_once(":\n").map(|(_, d)| d.to_string()).unwrap_or(e);
            return Err(format!("The destination can't be used:\n{detail}"));
        }
    };
    Ok((block, named, destination))
}

/// Write the draft into the config. Ok(true) when the file changed.
pub fn save(config_path: &Path, draft: &Draft, secrets: &dyn SecretStore) -> Result<bool, String> {
    let _guard = crate::sources::file_lock().lock().unwrap_or_else(|e| e.into_inner());
    let (block, named, _) = checked(config_path, draft, secrets)?;
    let text = read_text(config_path)?;
    let before_keys = file_destination(&text)?.map(|d| secret_refs(&d)).unwrap_or_default();
    for (key, value) in &named {
        if let Some(v) = value {
            secrets.set(key, v).map_err(|e| format!("Can't store the secret {key}: {}", e.0))?;
        }
    }
    let new = replaced(&text, &block);
    let changed = new != text;
    if changed {
        crate::sources::write(config_path, &new).map_err(|e| e.0)?;
    }
    // Secrets of ours the file no longer names.
    let kept: BTreeSet<&String> = named.iter().map(|(k, _)| k).collect();
    for key in before_keys.iter().filter(|k| k.starts_with("destination/") && !kept.contains(k)) {
        let _ = secrets.delete(key);
    }
    Ok(changed)
}

fn secret_refs(v: &Value) -> Vec<String> {
    match v {
        Value::Mapping(m) => {
            if m.len() == 1
                && let Some(k) = m.get("secret").and_then(Value::as_str)
            {
                return vec![k.to_string()];
            }
            m.values().flat_map(secret_refs).collect()
        }
        Value::Sequence(items) => items.iter().flat_map(secret_refs).collect(),
        _ => Vec::new(),
    }
}

/// Try the draft without saving it: Ok with what was reached, or Err with why not.
/// Blocking: call it off the UI thread.
pub fn test(config_path: &Path, draft: &Draft, secrets: &dyn SecretStore) -> Result<String, String> {
    match checked(config_path, draft, secrets)? {
        (_, _, Some(d)) => crate::sinks::probe::probe(&d),
        _ => Ok("Scans go to this computer's inventory only.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    const BASE: &str = "# mine\nversion: 1\nschedule:\n  interval: 1h\nemit_scan_outcomes: true\n";

    fn draft(kind: Kind, values: &[(&str, &str)], secrets: &[(&str, &str)]) -> Draft {
        Draft {
            kind,
            values: values.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            secrets: secrets.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn config(text: &str) -> (PathBuf, PathBuf) {
        let dir = crate::config::tests::tempdir();
        let path = dir.join("discovery.yaml");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    #[test]
    fn a_saved_destination_keeps_its_secret_in_the_store_and_the_rest_of_the_file() {
        let (_dir, path) = config(BASE);
        let store = MemorySecrets::default();
        let d = draft(Kind::SplunkHec, &[("url", "https://splunk.test:8088/services/collector/event"), ("index", "main")], &[("token", "tok-1")]);
        assert!(save(&path, &d, &store).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(BASE), "{text}");
        assert!(text.ends_with(
            "destination:\n  type: splunk_hec\n  url: \"https://splunk.test:8088/services/collector/event\"\n  token: {secret: \"destination/token\"}\n  index: \"main\"\n"
        ), "{text}");
        assert!(!text.contains("tok-1"));
        assert_eq!(store.get("destination/token").unwrap().as_deref(), Some("tok-1"));
        let current = read(&path).unwrap();
        assert_eq!(current.kind, Kind::SplunkHec);
        assert!(current.secrets_set.contains("token"));
        assert_eq!(current.values.get("index").map(String::as_str), Some("main"));

        // The scheduler's own load reads it, secret and all.
        let c = crate::config::load_with(&path, &|_: &str| Some(&[][..]), Some(&store)).unwrap().unwrap();
        assert!(matches!(c.destination, Some(Destination::SplunkHec { ref token, .. }) if token == "tok-1"));

        // Saved again with the token blank: kept. Then none: the block and the secret go.
        let d = draft(Kind::SplunkHec, &[("url", "https://splunk.test:8088/services/collector/event")], &[]);
        assert!(save(&path, &d, &store).unwrap());
        assert!(std::fs::read_to_string(&path).unwrap().contains("token: {secret: \"destination/token\"}"));
        assert!(save(&path, &Draft::default(), &store).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), BASE);
        assert_eq!(store.get("destination/token").unwrap(), None);
    }

    #[test]
    fn a_block_in_the_middle_is_replaced_in_place() {
        let text = "version: 1\ndestination:\n  type: webhook\n  url: https://old.test/\n\n# next\nemit_scan_outcomes: true\n";
        let (_dir, path) = config(text);
        let store = MemorySecrets::default();
        let d = draft(Kind::Webhook, &[("url", "https://new.test/hook")], &[(AUTHORIZATION, "Bearer abc")]);
        save(&path, &d, &store).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "version: 1\ndestination:\n  type: webhook\n  url: \"https://new.test/hook\"\n  headers:\n    Authorization: {secret: \"destination/authorization\"}\n\n# next\nemit_scan_outcomes: true\n"
        );
    }

    #[test]
    fn an_invalid_draft_is_refused_with_the_engines_message_and_nothing_written() {
        let (_dir, path) = config(BASE);
        let store = MemorySecrets::default();
        let d = draft(Kind::Elasticsearch, &[("url", "https://es.test/"), ("username", "elastic")], &[("api_key", "id:key")]);
        let err = save(&path, &d, &store).unwrap_err();
        assert!(err.contains("set api_key, or username and password, not both"), "{err}");
        assert!(!err.contains("id:key"));
        let d = draft(Kind::Webhook, &[("url", "ftp://x.test/")], &[]);
        let err = save(&path, &d, &store).unwrap_err();
        assert!(err.contains("destination.webhook: Value error, must be https"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), BASE);
        assert_eq!(store.get("destination/api_key").unwrap(), None);
    }

    #[test]
    fn a_csv_destination_is_shown_as_another_kind() {
        let (_dir, path) = config("version: 1\ndestination:\n  type: csv\n  path: out.csv\n");
        assert_eq!(read(&path).unwrap().other.as_deref(), Some("csv"));
    }
}
