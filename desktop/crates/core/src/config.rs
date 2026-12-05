//! The engine's `discovery.yaml`, as much of it as a scan needs.
//!
//! Port of engine 2.1.1161's `standalone/discovery_config.py`: `${NAME}` is read from the
//! environment and `{file: path}` from a file beside the config; ids are minted as the
//! engine mints them (UUIDv5 from names, so the same source has the same id in both); and
//! a source's fields are split into settings and credentials by the connector's declared
//! secret keys. Not ported: the schedule (headless runs once), YAML self-reference checks,
//! and most validation messages.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;
use uuid::Uuid;

/// The engine's namespace for minted ids (`_ID_NAMESPACE`).
pub const ID_NAMESPACE: Uuid = Uuid::from_u128(0xfb04595b_0284_4c6d_af3c_57dd3e1c5c0e);

#[derive(Deserialize)]
struct File {
    version: u32,
    #[serde(default = "yes")]
    enabled: bool,
    sources: Vec<SourceFile>,
    destination: Destination,
    #[serde(default = "yes")]
    emit_scan_outcomes: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct SourceFile {
    name: String,
    vendor: String,
    fields: Vec<FieldFile>,
    configs: Vec<ConfigFile>,
}

#[derive(Deserialize)]
struct FieldFile {
    key: String,
    value: String,
}

#[derive(Deserialize)]
struct ConfigFile {
    name: String,
    #[serde(default)]
    query: String,
    #[allow(dead_code)]
    query_language: String,
    lookback_window_seconds: i64,
}

#[derive(Deserialize, Clone, Debug)]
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

pub struct Config {
    pub scans: Vec<Scan>,
    pub destination: Destination,
    pub emit_scan_outcomes: bool,
}

/// One (source, config) pair: `ResolvedScan`.
#[derive(Debug, Clone)]
pub struct Scan {
    pub source_name: String,
    pub source_id: String,
    pub config_id: String,
    pub config_name: String,
    pub vendor: String,
    /// The config's query: a SIEM search, or for `local` a catalog document ("" for the
    /// vendored one).
    pub query: String,
    pub lookback_hours: i64,
    pub source_fields: BTreeMap<String, String>,
    pub credentials: BTreeMap<String, String>,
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

/// Load a config file. `sensitive_fields` names, per vendor, the field keys that are
/// credentials, or None for a vendor this build has no connector for. Returns None when
/// the file says `enabled: false`.
pub fn load(path: &Path, sensitive_fields: &dyn Fn(&str) -> Option<&'static [&'static str]>) -> Result<Option<Config>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let base = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut raw: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)?;
    resolve_files(&mut raw, &base)?;
    interpolate(&mut raw)?;
    let file: File = serde_yaml_ng::from_value(raw)?;
    if file.version != 1 {
        bail!("version must be 1");
    }
    if !file.enabled {
        return Ok(None);
    }
    {
        let Destination::Webhook { url, allow_insecure_http, .. } = &file.destination;
        let scheme = url.split("://").next().unwrap_or_default().to_lowercase();
        if !(scheme == "https" || (*allow_insecure_http && scheme == "http")) {
            bail!("destination url must be https");
        }
    }
    let mut scans = Vec::new();
    for source in file.sources {
        let secret_keys = sensitive_fields(&source.vendor)
            .with_context(|| format!("this engine has no connector for vendor '{}'", source.vendor))?;
        let (credentials, source_fields): (Vec<_>, Vec<_>) =
            source.fields.into_iter().partition(|f| secret_keys.contains(&f.key.as_str()));
        let source_fields: BTreeMap<_, _> = source_fields.into_iter().map(|f| (f.key, f.value)).collect();
        let credentials: BTreeMap<_, _> = credentials.into_iter().map(|f| (f.key, f.value)).collect();
        let source_id = source_id(&source.vendor, &source.name);
        for config in source.configs {
            scans.push(Scan {
                source_name: source.name.clone(),
                config_id: config_id(&source_id, &config.name),
                source_id: source_id.clone(),
                config_name: config.name,
                vendor: source.vendor.clone(),
                query: config.query,
                lookback_hours: lookback_hours(config.lookback_window_seconds),
                source_fields: source_fields.clone(),
                credentials: credentials.clone(),
            });
        }
    }
    Ok(Some(Config { scans, destination: file.destination, emit_scan_outcomes: file.emit_scan_outcomes }))
}

/// `{file: path}` as a field value or a query: the file's contents, read beside the
/// config. Only where the engine reads one: `sources[].fields[].value` and
/// `sources[].configs[].query`.
fn resolve_files(root: &mut serde_yaml_ng::Value, base: &Path) -> Result<()> {
    let Some(sources) = root.get_mut("sources").and_then(|s| s.as_sequence_mut()) else {
        return Ok(());
    };
    for source in sources {
        if let Some(fields) = source.get_mut("fields").and_then(|f| f.as_sequence_mut()) {
            for field in fields {
                if let Some(value) = field.get_mut("value") {
                    read_file_reference(value, base)?;
                }
            }
        }
        if let Some(configs) = source.get_mut("configs").and_then(|c| c.as_sequence_mut()) {
            for config in configs {
                if let Some(query) = config.get_mut("query") {
                    read_file_reference(query, base)?;
                }
            }
        }
    }
    Ok(())
}

fn read_file_reference(value: &mut serde_yaml_ng::Value, base: &Path) -> Result<()> {
    let Some(map) = value.as_mapping() else { return Ok(()) };
    let Some(file) = map.get("file").and_then(|f| f.as_str()) else {
        bail!("a mapping here must be {{file: path}}");
    };
    let path: PathBuf = if Path::new(file).is_absolute() { file.into() } else { base.join(file) };
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    *value = serde_yaml_ng::Value::String(text);
    Ok(())
}

/// `${NAME}` in every string, from the environment. An unset name is an error, as the
/// engine reports one at load.
fn interpolate(value: &mut serde_yaml_ng::Value) -> Result<()> {
    let reference = Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap();
    match value {
        serde_yaml_ng::Value::String(s) => {
            let mut missing = None;
            let replaced = reference.replace_all(s, |c: &regex::Captures| {
                std::env::var(&c[1]).unwrap_or_else(|_| {
                    missing = Some(c[1].to_string());
                    String::new()
                })
            });
            if let Some(name) = missing {
                bail!("${{{name}}} is not set");
            }
            *s = replaced.into_owned();
        }
        serde_yaml_ng::Value::Sequence(items) => items.iter_mut().try_for_each(interpolate)?,
        serde_yaml_ng::Value::Mapping(map) => map.iter_mut().try_for_each(|(_, v)| interpolate(v))?,
        _ => {}
    }
    Ok(())
}
