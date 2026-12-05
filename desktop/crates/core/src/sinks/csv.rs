//! A CSV file on this machine, one row per discovered agent, appended to: `csv_file.py`.
//! Only agents are written; an outcome or an MCP server is skipped. A cell that a
//! spreadsheet would read as a formula is quoted as text.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{AGENT_EVENT, Event, Sink, SinkError};

pub const COLUMNS: &[&str] = &[
    "observed_at",
    "source_id",
    "source_name",
    "source_vendor",
    "source_config_name",
    "external_id",
    "name",
    "last_seen",
    "runs_on",
    "platform",
    "task_id",
    "creation_source_type",
    "creation_source_vendor",
    "address_instance",
    "address_scope",
    "address_resource_kind",
    "address_resource_id",
    "host_name",
    "host_group",
    "os_version",
    "assigned_user",
    "install_path",
    "version",
    "classification",
    "llm_models",
    "tools",
    "sub_agents",
    "data_sources",
    "network_destinations",
    "identity_basis",
    "permissions",
    "service_names",
];
const LIST_SEPARATOR: &str = "; ";
const FORMULA_PREFIXES: &[char] = &['=', '+', '-', '@', '\t', '\r'];

pub struct Csv {
    path: PathBuf,
    file: File,
}

fn strerror(e: &std::io::Error) -> String {
    let s = e.to_string();
    s.split(" (os error").next().unwrap_or(&s).to_string()
}

impl Csv {
    /// Open for appending: refuses a file that starts with another header.
    pub fn open(path: &Path) -> Result<Self, String> {
        let cannot = |e: std::io::Error| format!("Cannot write the csv destination at {}: {}", path.display(), strerror(&e));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(cannot)?;
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > 0 {
                let mut text = String::new();
                File::open(path).map_err(cannot)?.read_to_string(&mut text).ok();
                let header: Vec<String> = parse_row(text.lines().next().unwrap_or_default());
                if header != COLUMNS {
                    return Err(format!(
                        "{} already exists with a header that is not the csv destination's columns; move it aside or set \
                         path to a new file, so rows of two layouts are not mixed in one file",
                        path.display()
                    ));
                }
            }
        }
        let mut file = OpenOptions::new().create(true).append(true).read(true).open(path).map_err(cannot)?;
        let len = file.seek(SeekFrom::End(0)).map_err(cannot)?;
        if len > 0 {
            let mut last = [0u8; 1];
            file.seek(SeekFrom::End(-1)).map_err(cannot)?;
            file.read_exact(&mut last).map_err(cannot)?;
            if last[0] != b'\n' {
                file.write_all(b"\r\n").map_err(cannot)?;
            }
        } else {
            file.write_all(line(&COLUMNS.iter().map(|c| c.to_string()).collect::<Vec<_>>()).as_bytes()).map_err(cannot)?;
        }
        file.flush().map_err(cannot)?;
        log::info!("Appending discovered agents to {}", path.display());
        Ok(Csv { path: path.to_path_buf(), file })
    }
}

/// A header row, as `csv.reader` reads it (quotes respected).
fn parse_row(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.trim_end_matches('\r').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => out.push(std::mem::take(&mut cell)),
            (c, _) => cell.push(c),
        }
    }
    out.push(cell);
    out
}

/// One row, as the `excel` dialect writes it: quoted only when it must be, `\r\n`.
fn line(cells: &[String]) -> String {
    let quoted: Vec<String> = cells
        .iter()
        .map(|c| if c.contains([',', '"', '\r', '\n']) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.clone() })
        .collect();
    quoted.join(",") + "\r\n"
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn join(items: Option<&Value>, key: Option<&str>) -> Option<String> {
    let items = items?.as_array()?;
    Some(items.iter().map(|i| text(key.map_or(Some(i), |k| i.get(k))).unwrap_or_default()).collect::<Vec<_>>().join(LIST_SEPARATOR))
}

fn row(event: &Event) -> Vec<String> {
    let null = Value::Null;
    let source = event.get("source").unwrap_or(&null);
    let agent = event.get("agent").unwrap_or(&null);
    let creation = agent.get("creation_source").unwrap_or(&null);
    let address = creation.get("address").unwrap_or(&null);
    let seen = creation.get("observations").unwrap_or(&null);
    let values = [
        text(event.get("observed_at")),
        text(source.get("id")),
        text(source.get("name")),
        text(source.get("vendor")),
        text(source.get("config_name")),
        text(agent.get("external_id")),
        text(agent.get("name")),
        text(agent.get("last_seen")),
        text(agent.get("runs_on")),
        text(agent.get("platform")),
        text(agent.get("task_id")),
        text(creation.get("type")),
        text(creation.get("vendor")),
        text(address.get("instance")),
        text(address.get("scope")),
        text(address.get("resource_kind")),
        text(address.get("resource_id")),
        text(seen.get("host_name")),
        text(seen.get("host_group")),
        text(seen.get("os_version")),
        text(seen.get("assigned_user")),
        text(seen.get("install_path")),
        text(seen.get("version")),
        text(seen.get("classification")),
        join(agent.get("llm_models"), Some("name")),
        join(agent.get("tools"), Some("name")),
        join(agent.get("sub_agents"), Some("name")),
        join(agent.get("data_sources"), Some("url")),
        join(creation.get("destinations"), Some("host")),
        text(creation.get("identity_basis")),
        join(seen.get("permissions"), None),
        join(seen.get("service_names"), None),
    ];
    values
        .into_iter()
        .map(|v| match v {
            None => String::new(),
            Some(v) if v.starts_with(FORMULA_PREFIXES) => format!("'{v}"),
            Some(v) => v,
        })
        .collect()
}

impl Sink for Csv {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        let rows: String = events.iter().filter(|e| e["event_type"] == AGENT_EVENT).map(|e| line(&row(e))).collect();
        if rows.is_empty() {
            return Ok(());
        }
        self.file
            .write_all(rows.as_bytes())
            .and_then(|()| self.file.flush())
            .map_err(|e| SinkError(format!("Could not write to the csv file at {}: {}", self.path.display(), strerror(&e))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agents_are_appended_as_rows_and_formulas_quoted() {
        let dir = std::env::temp_dir().join(format!("deckard-csv-{}", std::process::id()));
        let path = dir.join("agents.csv");
        let mut sink = Csv::open(&path).unwrap();
        let agent = json!({"event_type": AGENT_EVENT, "observed_at": "t", "source": {"name": "s"},
            "agent": {"external_id": "x", "name": "=cmd, \"q\"", "llm_models": [{"name": "a"}, {"name": "b"}]}});
        sink.publish(&[agent, json!({"event_type": "arthur.discovery.scan_outcome"})]).unwrap();
        drop(sink);
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(lines[0], COLUMNS.join(","));
        assert!(lines[1].starts_with("t,,s,,,x,\"'=cmd, \"\"q\"\"\","), "{}", lines[1]);
        assert!(lines[1].contains(",a; b,"));
        assert_eq!(lines.len(), 3);
        assert!(Csv::open(&path).is_ok());
        std::fs::write(&path, "other,header\r\n").unwrap();
        assert!(Csv::open(&path).err().unwrap().contains("already exists with a header"));
        std::fs::remove_dir_all(dir).ok();
    }
}
