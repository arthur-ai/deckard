//! The engine's `discovery.yaml`, as much of it as one scan needs.
//!
//! Port of `standalone/discovery_config.py`, cut to the spike: `${NAME}` is read from the
//! environment, ids are minted as the engine mints them (UUIDv5 from names, so the same
//! source has the same id in both), and a source's fields are split into settings and
//! credentials by the connector's declared secret keys. Not ported: `{file: path}`,
//! YAML self-reference checks, the schedule, and most of the validation.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;
use uuid::Uuid;

/// The engine's namespace for minted ids (`_ID_NAMESPACE`).
const ID_NAMESPACE: Uuid = Uuid::from_u128(0xfb04595b_0284_4c6d_af3c_57dd3e1c5c0e);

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
    #[serde(default)]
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
    #[allow(dead_code)]
    query: String,
    #[allow(dead_code)]
    query_language: String,
    lookback_window_seconds: i64,
}

#[derive(Deserialize, Clone)]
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
pub struct Scan {
    pub source_name: String,
    pub source_id: String,
    pub config_id: String,
    pub config_name: String,
    pub vendor: String,
    pub lookback_hours: i64,
    pub source_fields: BTreeMap<String, String>,
    pub credentials: BTreeMap<String, String>,
}

fn id(parts: &[&str]) -> String {
    Uuid::new_v5(&ID_NAMESPACE, parts.join(":").as_bytes()).to_string()
}

pub fn load(path: &std::path::Path) -> Result<Option<Config>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut raw: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text)?;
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
        let secret_keys = crate::connectors::sensitive_fields(&source.vendor)
            .with_context(|| format!("this engine has no connector for vendor '{}'", source.vendor))?;
        let (credentials, source_fields): (Vec<_>, Vec<_>) = source
            .fields
            .into_iter()
            .partition(|f| secret_keys.contains(&f.key.as_str()));
        let source_fields: BTreeMap<_, _> = source_fields.into_iter().map(|f| (f.key, f.value)).collect();
        let credentials: BTreeMap<_, _> = credentials.into_iter().map(|f| (f.key, f.value)).collect();
        let source_id = id(&[&source.vendor, &source.name]);
        for config in source.configs {
            scans.push(Scan {
                source_name: source.name.clone(),
                config_id: id(&[&source_id, &config.name]),
                source_id: source_id.clone(),
                config_name: config.name,
                vendor: source.vendor.clone(),
                lookback_hours: (config.lookback_window_seconds as f64 / 3600.0).ceil() as i64,
                source_fields: source_fields.clone(),
                credentials: credentials.clone(),
            });
        }
    }
    Ok(Some(Config {
        scans,
        destination: file.destination,
        emit_scan_outcomes: file.emit_scan_outcomes,
    }))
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
