//! Deckard's local inventory.
//!
//! The store is a destination like Elasticsearch or a webhook: it implements
//! [`deckard_core::Sink`] and keeps every event a scan sends, exactly as sent. What the app
//! shows is derived from those events when asked, with the same rules the Compose viewer
//! applies to Elasticsearch (`docker-compose/viewer/lib.mjs`): see [`Overview`].
//!
//! Beside the events it keeps one row per run of this machine's scanner
//! ([`LocalScanRecord`]). The engine's `local` source reports whether it could read the
//! scanner's folder, not which parts of the machine the scanner could not look at; those
//! are the scanner's status line, and the app shows them as blind spots.
//!
//! One SQLite file, compiled in (no system library). Times are stored as sent and as Unix
//! milliseconds for ordering.

mod facts;
mod news;
mod overview;

use std::path::Path;

use chrono::{DateTime, Utc};
use deckard_core::{Event, Sink, SinkError, AGENT_EVENT, MCP_SERVER_EVENT, SCAN_OUTCOME_EVENT};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub use facts::{tilde, Facts, Occurrence};
pub use news::{rfc3339, NewAgent, NewMcpServer, ScanNews};
pub use overview::{
    AgentStatus, AgentSummary, Attention, LastScan, McpServerSummary, Overview, RecentScan, SourceRef, SourceSummary, Stats,
    NEW_DAYS, NEW_SHOWN,
};

/// Bumped when the schema changes; `open` migrates older files forward.
const SCHEMA_VERSION: i64 = 2;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// The file was written by a newer Deckard.
    TooNew(i64),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "the inventory database failed: {e}"),
            Self::TooNew(v) => write!(
                f,
                "the inventory was written by a newer version of Deckard (schema {v}); update Deckard to open it"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// One run of this machine's scanner, as the app saw it. `blind_spots` are the status
/// line's branches that did not look (anything but `ok` and `absent`), as `(branch, why)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalScanRecord {
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    /// `ok` or `degraded` from the runner's status line, or `failed` when it produced none.
    pub state: String,
    pub rows: Option<u64>,
    pub blind_spots: Vec<(String, String)>,
    /// Why the run failed, when it did.
    pub error: Option<String>,
}

/// How many scans reported one agent, and when (newest first, at most 100).
#[derive(Debug, Clone, PartialEq)]
pub struct Sightings {
    pub total: u64,
    pub times: Vec<DateTime<Utc>>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (or create) the inventory at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::TooNew(version));
        }
        if version < 1 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS events (
                     id           INTEGER PRIMARY KEY,
                     event_type   TEXT    NOT NULL,
                     observed_at  TEXT    NOT NULL,
                     observed_ms  INTEGER NOT NULL,
                     source_id    TEXT,
                     config_name  TEXT,
                     external_id  TEXT,
                     succeeded    INTEGER,
                     body         TEXT    NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS events_agent
                     ON events (event_type, source_id, external_id, observed_ms);
                 CREATE INDEX IF NOT EXISTS events_scan
                     ON events (event_type, source_id, config_name, observed_ms);
                 CREATE TABLE IF NOT EXISTS local_scans (
                     id           INTEGER PRIMARY KEY,
                     started_at   TEXT    NOT NULL,
                     finished_at  TEXT    NOT NULL,
                     state        TEXT    NOT NULL,
                     rows         INTEGER,
                     blind_spots  TEXT    NOT NULL,
                     error        TEXT
                 );
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        if version < 2 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS acknowledged (
                     item_id  TEXT    PRIMARY KEY,
                     at_ms    INTEGER NOT NULL
                 );
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        Ok(Self { conn })
    }

    /// Keep `events` as sent. Events without a readable `observed_at` are kept with the
    /// time they arrived, so nothing a source sent is dropped.
    pub fn insert(&mut self, events: &[Event]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO events (event_type, observed_at, observed_ms, source_id, config_name,
                                     external_id, succeeded, body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for e in events {
                let event_type = e.get("event_type").and_then(|v| v.as_str()).unwrap_or("");
                let observed_at = e.get("observed_at").and_then(|v| v.as_str()).map(str::to_string);
                let ms = observed_at.as_deref().and_then(parse_ms).unwrap_or_else(|| Utc::now().timestamp_millis());
                let observed_at = observed_at.unwrap_or_else(|| ms_to_rfc3339(ms));
                let source = e.get("source");
                let s = |k: &str| source.and_then(|s| s.get(k)).and_then(|v| v.as_str());
                let external_id = match event_type {
                    AGENT_EVENT => e.pointer("/agent/external_id").and_then(|v| v.as_str()),
                    MCP_SERVER_EVENT => e.pointer("/mcp_server/external_id").and_then(|v| v.as_str()),
                    _ => None,
                };
                let succeeded = if event_type == SCAN_OUTCOME_EVENT {
                    e.pointer("/outcome/succeeded").and_then(|v| v.as_bool())
                } else {
                    None
                };
                stmt.execute(params![
                    event_type,
                    observed_at,
                    ms,
                    s("id"),
                    s("config_name"),
                    external_id,
                    succeeded,
                    serde_json::to_string(e).expect("a JSON value serializes"),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Mark Inbox items done, by the app's id for each.
    pub fn acknowledge(&mut self, ids: &[String], at: DateTime<Utc>) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("INSERT OR REPLACE INTO acknowledged (item_id, at_ms) VALUES (?1, ?2)")?;
            for id in ids {
                stmt.execute(params![id, at.timestamp_millis()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Open Inbox items again.
    pub fn reopen(&mut self, ids: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("DELETE FROM acknowledged WHERE item_id = ?1")?;
            for id in ids {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Every Inbox item marked done, and when.
    pub fn acknowledged(&self) -> Result<std::collections::HashMap<String, DateTime<Utc>>> {
        let mut stmt = self.conn.prepare("SELECT item_id, at_ms FROM acknowledged")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, ms) = row?;
            out.insert(id, DateTime::from_timestamp_millis(ms).unwrap_or_default());
        }
        Ok(out)
    }

    /// How many events the store holds, of every kind.
    pub fn event_count(&self) -> Result<u64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))? as u64)
    }

    /// Every event of one kind, oldest first, as sent.
    pub fn events_of(&self, event_type: &str) -> Result<Vec<Event>> {
        let mut stmt = self
            .conn
            .prepare("SELECT body FROM events WHERE event_type = ?1 ORDER BY observed_ms, id")?;
        let rows = stmt.query_map([event_type], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for body in rows {
            out.push(serde_json::from_str(&body?).unwrap_or(Event::Null));
        }
        Ok(out)
    }

    pub fn record_local_scan(&mut self, r: &LocalScanRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO local_scans (started_at, finished_at, state, rows, blind_spots, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                r.started_at.to_rfc3339(),
                r.finished_at.to_rfc3339(),
                r.state,
                r.rows.map(|n| n as i64),
                serde_json::to_string(&r.blind_spots).expect("serializable"),
                r.error,
            ],
        )?;
        Ok(())
    }

    /// The most recent run of this machine's scanner, if it ever ran.
    pub fn last_local_scan(&self) -> Result<Option<LocalScanRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT started_at, finished_at, state, rows, blind_spots, error
                 FROM local_scans ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )
            .optional()?
            .map(|(started, finished, state, rows, blind, error)| LocalScanRecord {
                started_at: parse_utc(&started).unwrap_or_default(),
                finished_at: parse_utc(&finished).unwrap_or_default(),
                state,
                rows: rows.map(|n| n as u64),
                blind_spots: serde_json::from_str(&blind).unwrap_or_default(),
                error,
            }))
    }

    /// Everything the agents view shows, as of `now`.
    pub fn overview(&self, now: DateTime<Utc>) -> Result<Overview> {
        overview::build(&self.conn, now)
    }

    /// The scans that reported one agent.
    pub fn sightings(&self, source_id: &str, external_id: &str) -> Result<Sightings> {
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE event_type = ?1 AND source_id = ?2 AND external_id = ?3",
            params![AGENT_EVENT, source_id, external_id],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT observed_ms FROM events WHERE event_type = ?1 AND source_id = ?2 AND external_id = ?3
             ORDER BY observed_ms DESC, id DESC LIMIT 100",
        )?;
        let times = stmt
            .query_map(params![AGENT_EVENT, source_id, external_id], |r| r.get::<_, i64>(0))?
            .filter_map(|ms| ms.ok().and_then(DateTime::from_timestamp_millis))
            .collect();
        Ok(Sightings { total: total as u64, times })
    }
}

impl Sink for Store {
    fn publish(&mut self, events: &[Event]) -> std::result::Result<(), SinkError> {
        self.insert(events).map_err(|e| SinkError(format!("local inventory: {e}")))
    }
}

pub(crate) fn parse_utc(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

pub(crate) fn parse_ms(s: &str) -> Option<i64> {
    parse_utc(s).map(|t| t.timestamp_millis())
}

pub(crate) fn ms_to_rfc3339(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
