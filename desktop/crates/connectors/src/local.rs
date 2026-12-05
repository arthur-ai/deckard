//! This machine's scan, read from the folder the scanner writes.
//!
//! Port of engine 2.1.1161's `discovery/endpoint/local/` (`connector.py`, `machine.py`).
//! The folder holds two files: `inventory.json`, the collector's evidence rows, and
//! `machine.json`, who the machine is. One machine, so one failure is the scan's: an
//! empty folder, a payload that does not decode, or one older than the lookback fails
//! the scan with the reason rather than succeeding with nothing.
//!
//! M1 CONTRACT: `LocalScan` and `run` are what `app` calls. Fields may be added (with
//! defaults); the signature stays.

use std::{
    collections::BTreeMap,
    io::Read,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Duration, Utc};
use deckard_classify::Matcher;
use deckard_core::{
    Sink,
    config::{self, Scan},
    coverage::DeviceCoverage,
    py,
    pyjson::{self, PyValue},
    scan::{self, Publisher, Record, ScanError},
    time::isoformat_utc,
};
use serde_json::Value;

use crate::endpoint::{
    envelope::{Envelope, MAX_DECOMPRESSED_BYTES, read_document},
    records::{Device, reason, records_from_rows},
};

pub const VENDOR: &str = "local";
/// The one source field, required: the folder the collector wrote into.
pub const INVENTORY_DIR_FIELD: &str = "inventory_dir";
pub const INVENTORY_FILE: &str = "inventory.json";
pub const MACHINE_FILE: &str = "machine.json";
const MAX_MACHINE_FILE_BYTES: usize = 64 * 1024;
const LOCAL_INVENTORY_ERROR: &str = "LocalInventoryError";

/// `LocalConnector.SENSITIVE_FIELDS`: none.
pub const SENSITIVE_FIELDS: &[&str] = &[];

/// One scan of the `local` source.
#[derive(Debug, Clone)]
pub struct LocalScan {
    pub source_id: String,
    pub source_name: String,
    pub config_name: String,
    /// The folder holding `inventory.json` and `machine.json`.
    pub folder: PathBuf,
}

impl LocalScan {
    /// The scan as a `discovery.yaml` would describe it: the vendored catalog, no
    /// lookback.
    pub fn to_scan(&self) -> Scan {
        Scan {
            source_name: self.source_name.clone(),
            source_id: self.source_id.clone(),
            config_id: config::config_id(&self.source_id, &self.config_name),
            config_name: self.config_name.clone(),
            vendor: VENDOR.to_string(),
            query: String::new(),
            query_language: "none".to_string(),
            lookback_window_seconds: 0,
            lookback_hours: 0,
            source_fields: BTreeMap::from([(INVENTORY_DIR_FIELD.to_string(), self.folder.display().to_string())]),
            credentials: BTreeMap::new(),
        }
    }
}

/// Read the folder, match it against the catalog, and publish every record found and
/// then one scan outcome, as the engine's `local` source does. Never panics: a failure
/// is reported in the outcome.
pub fn run(scan: &LocalScan, sink: &mut dyn Sink) {
    run_scan(&scan.to_scan(), sink, true);
}

/// `run` for any (source, config) of vendor `local`: its own catalog (the config's
/// `query`), its own lookback. Returns the outcome payload.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool) -> Value {
    let mut publisher = scan::start(scan, sink);
    let result = catch_unwind(AssertUnwindSafe(|| scan_folder(&mut publisher, Utc::now())))
        .unwrap_or_else(|panic| Err(ScanError::other("RuntimeError", panic_message(panic))));
    scan::finish(publisher, result, emit_scan_outcomes)
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the local connector panicked".into())
}

fn local_error(message: String) -> ScanError {
    ScanError::other(LOCAL_INVENTORY_ERROR, message)
}

/// `LocalConnector.scan`, publishing as it goes. `now` is the clock the lookback reads.
fn scan_folder(publisher: &mut Publisher<'_>, now: DateTime<Utc>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let folder = folder_from(&scan.source_fields)?;
    let device = read_machine(&folder)?;
    let matcher = Matcher::from_source(Some(scan.query.as_str()).filter(|q| !q.is_empty())).map_err(|e| {
        if e.configuration { ScanError::Configuration(e.message) } else { ScanError::other("ValueError", e.message) }
    })?;
    log::info!(
        "Local scan reading {folder} for {} ({}), catalog {}, {} agent(s)",
        device.name.as_deref().unwrap_or("None"),
        device.device_key,
        matcher.catalog_sha(),
        matcher.agent_count()
    );

    publisher.set_device_coverage(DeviceCoverage { devices_read: 1, devices_in_scope: 1, ..Default::default() });
    let unreadable = |publisher: &mut Publisher<'_>, why: &str, error: ScanError| {
        if let Some(coverage) = publisher.device_coverage_mut() {
            coverage.count_unreadable(why, Some(device.unreadable(why)));
        }
        error
    };

    let path = join(&folder, INVENTORY_FILE);
    let Some(payload) = read_payload(&path)? else {
        return Err(unreadable(
            publisher,
            reason::NEVER_REPORTED,
            ScanError::Configuration(format!(
                "{path} does not exist: the collector has not written a scan into {folder}, or its first run \
                 failed. Run it with ARTHUR_OUT_DIR set to this folder."
            )),
        ));
    };
    let (rows, ignored) = match read_document(&payload) {
        Envelope::Ok { rows, ignored } => (rows, ignored),
        Envelope::Malformed(detail) => {
            return Err(unreadable(
                publisher,
                reason::MALFORMED,
                local_error(format!("{path} could not be read: {detail}")),
            ));
        }
    };
    let read = records_from_rows(&device, &rows, &matcher, VENDOR, &ignored)
        .map_err(|e| ScanError::other("ValidationError", e.0))?;
    if let Some(why) = read.unreadable {
        return Err(unreadable(publisher, why, local_error(format!("{path} could not be used ({why})"))));
    }
    let last_seen = read.last_seen.expect("records_from_rows dates every payload it reads");
    if scan.lookback_hours > 0 {
        let since = now - Duration::hours(scan.lookback_hours);
        if last_seen < since {
            return Err(unreadable(
                publisher,
                reason::NOT_REPORTED_IN_WINDOW,
                local_error(format!(
                    "The scan in {folder} was taken {}, before this source's {}h lookback. Run the collector again \
                     to refresh it.",
                    isoformat_utc(last_seen),
                    scan.lookback_hours
                )),
            ));
        }
    }

    if let Some(coverage) = publisher.device_coverage_mut() {
        coverage.devices_decoded = 1;
    }
    log::info!(
        "Local scan from {}: {} row(s), {} agent(s)",
        isoformat_utc(last_seen),
        rows.len(),
        read.records.len()
    );
    publisher.publish(read.records.into_iter().map(Record::Agent).collect())
}

/// `str(Path(value))` for an absolute POSIX path: repeated separators and `.` parts
/// collapsed, a trailing separator dropped, and exactly two leading slashes kept.
fn python_path(value: &str) -> String {
    let lead = if value.starts_with("//") && !value.starts_with("///") { "//" } else { "/" };
    let parts: Vec<&str> = value.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    format!("{lead}{}", parts.join("/"))
}

/// `folder / name`, as a `Path` prints it.
fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') { format!("{folder}{name}") } else { format!("{folder}/{name}") }
}

/// `_folder_from`: the folder, absolute.
fn folder_from(fields: &BTreeMap<String, String>) -> Result<String, ScanError> {
    let value = py::strip(fields.get(INVENTORY_DIR_FIELD).map(String::as_str).unwrap_or_default());
    if value.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Local source is missing required field {INVENTORY_DIR_FIELD}: the folder the endpoint collector wrote \
             its scan into."
        )));
    }
    if !value.starts_with('/') {
        return Err(ScanError::Configuration(format!("Local source's {INVENTORY_DIR_FIELD} must be an absolute path")));
    }
    let folder = python_path(value);
    if !Path::new(&folder).is_dir() {
        return Err(ScanError::Configuration(format!(
            "Local source's {INVENTORY_DIR_FIELD} {folder} is not a directory this engine can see. In a container, \
             mount the collector's folder there."
        )));
    }
    Ok(folder)
}

/// `OSError.strerror`: the OS's text without Rust's ` (os error N)`.
fn strerror(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(i) => text[..i].to_string(),
        None => text,
    }
}

enum Opened {
    Missing,
    Bytes(Vec<u8>),
}

/// At most `limit + 1` bytes of the file, so an oversized one is refused unread.
fn read_bounded(path: &str, limit: usize) -> std::io::Result<Opened> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Opened::Missing),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut out)?;
    Ok(Opened::Bytes(out))
}

/// `_read_payload`: the file's bytes, None if it is absent.
fn read_payload(path: &str) -> Result<Option<Vec<u8>>, ScanError> {
    match read_bounded(path, MAX_DECOMPRESSED_BYTES) {
        Ok(Opened::Missing) => Ok(None),
        Ok(Opened::Bytes(b)) => Ok(Some(b)),
        Err(e) => Err(local_error(format!("Cannot read {path}: {}", strerror(&e)))),
    }
}

/// `read_machine`: the device every record from this folder is addressed to.
fn read_machine(folder: &str) -> Result<Device, ScanError> {
    let path = join(folder, MACHINE_FILE);
    let config = |m: String| ScanError::Configuration(m);
    let raw = match read_bounded(&path, MAX_MACHINE_FILE_BYTES) {
        Ok(Opened::Bytes(b)) => b,
        Ok(Opened::Missing) => {
            return Err(config(format!(
                "{path} does not exist. The script that ran the collector writes it beside the inventory, naming the \
                 machine it scanned; without it the scan cannot say which machine the agents are on."
            )));
        }
        Err(e) => return Err(config(format!("Cannot read {path}: {}", strerror(&e)))),
    };
    if raw.len() > MAX_MACHINE_FILE_BYTES {
        return Err(config(format!("{path} is larger than {MAX_MACHINE_FILE_BYTES} bytes")));
    }
    let Ok(doc) = pyjson::loads(&raw) else {
        return Err(config(format!("{path} is not valid JSON")));
    };
    let PyValue::Dict(doc) = doc else {
        return Err(config(format!("{path} must be a JSON object")));
    };
    // `_string`: absent or null is None; a string is stripped, and blank is None.
    let string = |key: &str| -> Result<Option<String>, ScanError> {
        match doc.get(key) {
            None | Some(PyValue::None) => Ok(None),
            Some(PyValue::Str(s)) => Ok(Some(py::strip(s).to_string()).filter(|s| !s.is_empty())),
            Some(_) => Err(config(format!("{path}: {key} must be a string"))),
        }
    };
    let Some(device_key) = string("device_id")? else {
        return Err(config(format!(
            "{path} has no device_id: the machine's stable id, its platform UUID on macOS, /etc/machine-id on \
             Linux, or MachineGuid on Windows"
        )));
    };
    let name = string("hostname")?;
    let os_version = string("os_version")?;
    let platform = match string("platform")? {
        None => None,
        Some(p) => {
            // `Platform(value.lower())`: Python lowercases Unicode; these three are ASCII.
            let p = p.to_lowercase();
            if !["darwin", "linux", "windows"].contains(&p.as_str()) {
                return Err(config(format!("{path}: platform must be darwin, linux or windows")));
            }
            Some(p)
        }
    };
    Ok(Device { device_key, name, os_version, platform, runs_on: "endpoint", ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_as_python_prints_them() {
        assert_eq!(python_path("/a//b/./c/"), "/a/b/c");
        assert_eq!(python_path("//a/b"), "//a/b");
        assert_eq!(python_path("///a"), "/a");
        assert_eq!(python_path("/"), "/");
        assert_eq!(python_path("/a/../b"), "/a/../b");
    }
}
