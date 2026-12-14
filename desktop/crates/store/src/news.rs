//! What one scan brought that the store had never seen: what a notification says.
//!
//! An agent or MCP server is new to Deckard when its source never reported it before this
//! scan: the earliest event for its `(source.id, external_id)` is no older than the scan's
//! start. A source's first successful scan is its baseline: everything in it is "found",
//! not "new", and the app summarises it in the window instead of alerting per agent.

use chrono::{DateTime, Utc};
use deckard_core::{Event, AGENT_EVENT, MCP_SERVER_EVENT, SCAN_OUTCOME_EVENT};
use rusqlite::params;
use serde_json::Value;

use crate::overview::mcp_is_unauthenticated;
use crate::{parse_ms, Result, Store};

/// What a finished scan means for notifications.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanNews {
    pub source_id: String,
    pub source_name: String,
    pub config_name: String,
    pub succeeded: bool,
    /// The source's first successful scan: nothing in it is "new".
    pub baseline: bool,
    /// Agents in this scan that the source never reported before, oldest-named first.
    pub new_agents: Vec<NewAgent>,
    /// MCP servers in this scan that the source never reported before: those that take
    /// requests with no authentication first, then by name.
    pub new_mcp_servers: Vec<NewMcpServer>,
    /// How many agents this scan reported.
    pub agents_reported: u64,
    pub error: Option<String>,
    /// Scopes the scan was refused and machines it couldn't read.
    pub denied_scopes: usize,
    pub devices_unreadable: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAgent {
    pub external_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMcpServer {
    pub external_id: String,
    pub name: String,
    /// Remote, and its record says it takes requests with no authentication.
    pub unauthenticated: bool,
}

impl Store {
    /// The news in the scan that `outcome` (a `scan_outcome` event, already stored) ended.
    pub fn scan_news(&self, outcome: &Event) -> Result<Option<ScanNews>> {
        if outcome.get("event_type").and_then(Value::as_str) != Some(SCAN_OUTCOME_EVENT) {
            return Ok(None);
        }
        let s = |p: &str| outcome.pointer(p).and_then(Value::as_str).map(str::to_string);
        let Some(source_id) = s("/source/id") else { return Ok(None) };
        let source_name = s("/source/name").unwrap_or_else(|| source_id.clone());
        let config_name = s("/source/config_name").unwrap_or_default();
        let succeeded = outcome.pointer("/outcome/succeeded").and_then(Value::as_bool).unwrap_or(false);
        let observed_ms = s("/observed_at").as_deref().and_then(parse_ms).unwrap_or_else(|| Utc::now().timestamp_millis());
        // Agents are published before their outcome, after the scan started.
        let started_ms = s("/outcome/started_at").as_deref().and_then(parse_ms).unwrap_or(observed_ms);

        let earlier_successes: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events
             WHERE event_type = ?1 AND source_id = ?2 AND config_name IS ?3 AND succeeded = 1 AND observed_ms < ?4",
            params![SCAN_OUTCOME_EVENT, source_id, config_name, started_ms],
            |r| r.get(0),
        )?;

        let agents_reported: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events
             WHERE event_type = ?1 AND source_id = ?2 AND config_name IS ?3 AND observed_ms BETWEEN ?4 AND ?5",
            params![AGENT_EVENT, source_id, config_name, started_ms, observed_ms],
            |r| r.get(0),
        )?;

        let mut new_agents = Vec::new();
        let mut new_mcp_servers = Vec::new();
        if succeeded {
            for (external_id, record) in self.first_seen(AGENT_EVENT, "agent", &source_id, started_ms, observed_ms)? {
                let name = record.get("name").and_then(Value::as_str).unwrap_or(&external_id).to_string();
                new_agents.push(NewAgent { external_id, name });
            }
            new_agents.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.external_id.cmp(&b.external_id)));
            for (external_id, record) in self.first_seen(MCP_SERVER_EVENT, "mcp_server", &source_id, started_ms, observed_ms)? {
                let name = record.get("name").and_then(Value::as_str).unwrap_or(&external_id).to_string();
                new_mcp_servers.push(NewMcpServer { unauthenticated: mcp_is_unauthenticated(&record), external_id, name });
            }
            new_mcp_servers.sort_by(|a, b| {
                b.unauthenticated
                    .cmp(&a.unauthenticated)
                    .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then(a.external_id.cmp(&b.external_id))
            });
        }

        Ok(Some(ScanNews {
            source_id,
            source_name,
            config_name,
            succeeded,
            baseline: succeeded && earlier_successes == 0,
            new_agents,
            new_mcp_servers,
            agents_reported: agents_reported as u64,
            error: s("/outcome/error"),
            denied_scopes: outcome.pointer("/outcome/denied_scopes").and_then(Value::as_array).map_or(0, Vec::len),
            devices_unreadable: outcome
                .pointer("/outcome/device_coverage/devices_unreadable")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        }))
    }
}

impl Store {
    /// The records of `event_type` whose source first reported them between `from_ms` and
    /// `to_ms`, each as its latest event's `key` object, by external id.
    fn first_seen(&self, event_type: &str, key: &str, source_id: &str, from_ms: i64, to_ms: i64) -> Result<Vec<(String, Value)>> {
        let mut stmt = self.conn.prepare(
            "SELECT external_id, MIN(observed_ms) AS first, MAX(id) AS latest
             FROM events WHERE event_type = ?1 AND source_id = ?2 AND external_id IS NOT NULL
             GROUP BY external_id HAVING first >= ?3 AND first <= ?4",
        )?;
        let rows: Vec<(String, i64)> = stmt
            .query_map(params![event_type, source_id, from_ms, to_ms], |r| Ok((r.get(0)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (external_id, latest) in rows {
            let body: String = self.conn.query_row("SELECT body FROM events WHERE id = ?1", [latest], |r| r.get(0))?;
            let mut body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            out.push((external_id, body.get_mut(key).map(Value::take).unwrap_or(Value::Null)));
        }
        Ok(out)
    }
}

/// An RFC 3339 time, for tests and callers building events.
pub fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}
