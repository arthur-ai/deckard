//! Turning one machine's rows into records. Nothing here knows which carrier.
//!
//! Port of `records_from_rows` and what it calls in the engine's
//! `discovery/endpoint/records.py`, with `ManagedDevice` from `device.py` and the parts of
//! arthur-common's `DiscoveredAgentRecord` / `EndpointAgentCreationSource` /
//! `AgentObservations` validators that change what a record carries
//! (`home_relative_path`, the occurrence cap and de-duplication).
//!
//! NOT PRODUCED: the engine's `CorroboratingRecord`s, one per catalog identifier a
//! finding matched. The standalone sink drops them unsent, so no event carries them.

use chrono::{DateTime, Utc};
use deckard_classify::{Finding, Matcher, Occurrence, Row};
use deckard_core::{coverage::UnreadableDevice, py, time::from_unix_seconds};
use serde_json::{Map, Value, json};

/// `MAX_OCCURRENCES`.
pub const MAX_OCCURRENCES: usize = 100;

/// One machine, as `ManagedDevice` describes it: only what a folder can say.
#[derive(Debug, Clone)]
pub struct Device {
    pub device_key: String,
    pub name: Option<String>,
    pub os_version: Option<String>,
    /// darwin, linux or windows.
    pub platform: Option<String>,
    /// `RunsOn` value: `endpoint` for the machine in front of someone.
    pub runs_on: &'static str,
}

impl Device {
    /// This device as the run lists it when its payload could not be read.
    pub fn unreadable(&self, reason: &str) -> UnreadableDevice {
        UnreadableDevice {
            device_key: self.device_key.clone(),
            name: self.name.clone(),
            location: None,
            reason: reason.to_string(),
            last_reported: None,
        }
    }
}

/// `UnreadableReason`.
pub mod reason {
    pub const NEVER_REPORTED: &str = "never-reported";
    pub const MALFORMED: &str = "malformed";
    pub const NO_DEVICE_ID: &str = "no-device-id";
    pub const NO_SCAN_TIME: &str = "no-scan-time";
    /// `vm_inventory.NOT_REPORTED_IN_WINDOW`.
    pub const NOT_REPORTED_IN_WINDOW: &str = "not-reported-in-window";
}

/// One device's records, or why it has none to give (`DeviceRead`).
#[derive(Debug, Clone, Default)]
pub struct DeviceRead {
    pub records: Vec<Value>,
    pub unreadable: Option<&'static str>,
    pub last_seen: Option<DateTime<Utc>>,
}

/// A record the models refuse: pydantic's `ValidationError`, which ends the scan.
#[derive(Debug, Clone)]
pub struct ValidationError(pub String);

/// `home_relative_path`: a person's home directory written as `~`.
///
/// The engine's regex, by hand (it needs look-aheads): `/Users/<name>` (any case, not
/// `Shared`), `/home/<name>` (not `linuxbrew`), `<drive>:\Users\<name>` (any case, either
/// separator, not `Public`, `Default`, `Default User` or `All Users`). The rest of the
/// path, from its next separator, is kept. Python's `$` also matches before a final
/// newline, so a name followed by `\n` alone is still that name for the exclusions.
pub fn home_relative_path(path: &str) -> String {
    fn at_end(s: &str) -> bool {
        s.is_empty() || s == "\n"
    }
    fn prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
        (s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)).then(|| &s[p.len()..])
    }
    fn excluded(rest: &str, names: &[&str], seps: &[char], ci: bool) -> bool {
        names.iter().any(|n| {
            let after = if ci { prefix_ci(rest, n) } else { rest.strip_prefix(n) };
            after.is_some_and(|a| at_end(a) || a.starts_with(seps))
        })
    }
    // Then a name (one character or more, up to the next separator), then the rest.
    fn split<'a>(rest: &'a str, seps: &[char]) -> Option<&'a str> {
        let end = rest.find(seps).unwrap_or(rest.len());
        (end > 0).then(|| &rest[end..])
    }

    let tail = if let Some(rest) = prefix_ci(path, "/Users/") {
        (!excluded(rest, &["Shared"], &['/'], true)).then(|| split(rest, &['/'])).flatten()
    } else if let Some(rest) = path.strip_prefix("/home/") {
        (!excluded(rest, &["linuxbrew"], &['/'], false)).then(|| split(rest, &['/'])).flatten()
    } else {
        let mut chars = path.chars();
        let windows = match (chars.next(), chars.next(), chars.next()) {
            (Some(d), Some(':'), Some('\\' | '/')) if d.is_ascii_alphabetic() => {
                prefix_ci(&path[3..], "Users").and_then(|r| r.strip_prefix(['\\', '/']))
            }
            _ => None,
        };
        windows.and_then(|rest| {
            let seps = ['\\', '/'];
            (!excluded(rest, &["Public", "Default", "Default User", "All Users"], &seps, true))
                .then(|| split(rest, &seps))
                .flatten()
        })
    };
    match tail {
        Some(rest) => format!("~{rest}"),
        None => path.to_string(),
    }
}

/// An occurrence as `AgentOccurrence` keeps it: its path home-relative.
fn rewritten(o: &Occurrence) -> Occurrence {
    Occurrence { kind: o.kind.clone(), path: o.path.as_deref().map(home_relative_path), version: o.version.clone() }
}

fn unique(found: impl IntoIterator<Item = Occurrence>) -> Vec<Occurrence> {
    let mut out: Vec<Occurrence> = Vec::new();
    for o in found {
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}

/// `_occurrences`: every place, each once; empty when that is one place; capped.
fn occurrences(found: &[Occurrence], external_id: &str) -> Vec<Occurrence> {
    let unique = unique(found.iter().map(rewritten));
    if unique.len() < 2 {
        return Vec::new();
    }
    if unique.len() > MAX_OCCURRENCES {
        log::warn!(
            "{external_id}: {} places found the agent; the record carries the first {MAX_OCCURRENCES}",
            unique.len()
        );
    }
    unique.into_iter().take(MAX_OCCURRENCES).collect()
}

fn occurrence_json(o: &Occurrence) -> Value {
    let mut m = Map::new();
    if let Some(k) = &o.kind {
        m.insert("kind".into(), json!(k));
    }
    if let Some(p) = &o.path {
        m.insert("path".into(), json!(p));
    }
    if let Some(v) = &o.version {
        m.insert("version".into(), json!(v));
    }
    Value::Object(m)
}

fn put(m: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(v) = value {
        m.insert(key.into(), json!(v));
    }
}

/// `SourceAddress`'s identity check on `instance` and `resource_id`.
fn identity(field: &str, value: &str) -> Result<(), ValidationError> {
    if value.is_empty() {
        return Err(ValidationError(format!(
            "1 validation error for SourceAddress\n{field}\n  String should have at least 1 character \
             [type=string_too_short, input_value='', input_type=str]"
        )));
    }
    if py::strip(value).is_empty() {
        return Err(ValidationError(format!(
            "1 validation error for SourceAddress\n{field}\n  Value error, must contain a non-whitespace character \
             [type=value_error, input_value={}, input_type=str]",
            py::repr(value)
        )));
    }
    Ok(())
}

/// `_source_for`: what this source saw, as an `EndpointAgentCreationSource` dumps.
fn source_for(finding: &Finding, device: &Device, vendor: &str, external_id: &str) -> Result<Value, ValidationError> {
    identity("instance", &device.device_key)?;
    identity("resource_id", &finding.primary_id)?;
    let mut address = Map::new();
    address.insert("instance".into(), json!(device.device_key));
    address.insert("resource_kind".into(), json!(finding.primary_kind));
    address.insert("resource_id".into(), json!(finding.primary_id));

    let mut observations = Map::new();
    put(&mut observations, "install_path", finding.install_path.as_deref().map(home_relative_path).as_deref());
    let occurrences: Vec<Value> =
        unique(occurrences(&finding.occurrences, external_id)).iter().map(occurrence_json).collect();
    observations.insert("occurrences".into(), Value::Array(occurrences));
    put(&mut observations, "version", finding.version.as_deref());
    put(&mut observations, "host_name", device.name.as_deref());
    put(&mut observations, "os_version", device.os_version.as_deref());
    observations.insert("permissions".into(), json!(finding.permissions));
    observations.insert("service_names".into(), json!([]));
    put(&mut observations, "classification", Some(finding.classification.as_str()).filter(|c| !c.is_empty()));

    Ok(json!({
        "vendor": vendor,
        "address": address,
        "observations": observations,
        "type": "ENDPOINT",
    }))
}

/// `records_from_rows`: one device's records from a payload already decoded. `ignored`
/// is the envelope's: the members its rows carried that the spec does not name.
pub fn records_from_rows(
    device: &Device,
    rows: &[Row],
    matcher: &Matcher,
    vendor: &str,
    ignored: &[String],
) -> Result<DeviceRead, ValidationError> {
    if !ignored.is_empty() {
        log::warn!(
            "{}: the payload's rows carry member(s) the spec does not name, ignored unread: {}",
            device.device_key,
            ignored.join(", ")
        );
    }
    if py::strip(&device.device_key).is_empty() {
        log::warn!(
            "a device record carried no id; skipped, because a blank device key silently merges devices rather than failing"
        );
        return Ok(DeviceRead { unreadable: Some(reason::NO_DEVICE_ID), ..Default::default() });
    }

    let result = matcher.match_rows(rows);
    if result.dropped > 0 {
        log::warn!(
            "{}: {} row(s) dropped by the matcher; a route is missing from the catalog",
            device.device_key,
            result.dropped
        );
    }
    if !result.complete() {
        log::info!(
            "{}: {} branch(es) could not look ({})",
            device.device_key,
            result.gaps.len(),
            result.gaps.iter().map(|g| format!("{}={}", g.id, g.extra)).collect::<Vec<_>>().join(", ")
        );
    }

    // `_last_seen`: the scan's own timestamp. A folder has no MDM report date to fall
    // back on.
    let Some(last_seen) = result.scanned_at().and_then(from_unix_seconds) else {
        log::warn!(
            "{}: payload carries no scan timestamp and the MDM reported no date; skipped, because last_seen \
             is required and inventing one would date the record to the poll",
            device.device_key
        );
        return Ok(DeviceRead { unreadable: Some(reason::NO_SCAN_TIME), ..Default::default() });
    };

    let mut records = Vec::with_capacity(result.findings.len());
    for finding in &result.findings {
        let external_id = format!("{}:{}", device.device_key, finding.agent_id);
        let mut record = Map::new();
        record.insert("external_id".into(), json!(external_id));
        record.insert("name".into(), json!(finding.name));
        record.insert("last_seen".into(), json!(deckard_core::time::pydantic_datetime(last_seen.fixed_offset())));
        record.insert("runs_on".into(), json!(device.runs_on));
        put(&mut record, "platform", device.platform.as_deref());
        record.insert("creation_source".into(), source_for(finding, device, vendor, &external_id)?);
        records.push(Value::Object(record));
    }
    Ok(DeviceRead { records, unreadable: None, last_seen: Some(last_seen) })
}

#[cfg(test)]
mod tests {
    use super::home_relative_path as h;

    /// Each as arthur-common's regex answers it.
    #[test]
    fn home_directories() {
        assert_eq!(h("/Users/dana/.local/bin/claude"), "~/.local/bin/claude");
        assert_eq!(h("/users/dana"), "~");
        assert_eq!(h("/Users/Shared/x"), "/Users/Shared/x");
        assert_eq!(h("/Users/shared"), "/Users/shared");
        assert_eq!(h("/Users/Shared\n"), "/Users/Shared\n");
        assert_eq!(h("/Users/SharedX/a"), "~/a");
        assert_eq!(h("/Users/"), "/Users/");
        assert_eq!(h("/Users//a"), "/Users//a");
        assert_eq!(h("/home/dana/x\\y"), "~/x\\y");
        assert_eq!(h("/home/linuxbrew/.linuxbrew/bin/x"), "/home/linuxbrew/.linuxbrew/bin/x");
        assert_eq!(h("/HOME/dana/x"), "/HOME/dana/x");
        assert_eq!(h("/root/.claude"), "/root/.claude");
        assert_eq!(h("C:\\Users\\dana\\AppData"), "~\\AppData");
        assert_eq!(h("c:/users/dana"), "~");
        assert_eq!(h("C:\\Users\\Default User\\x"), "C:\\Users\\Default User\\x");
        assert_eq!(h("C:\\Users\\Default Userx\\x"), "~\\x");
        assert_eq!(h("C:\\Users\\all users"), "C:\\Users\\all users");
        assert_eq!(h("/opt/x"), "/opt/x");
    }
}
