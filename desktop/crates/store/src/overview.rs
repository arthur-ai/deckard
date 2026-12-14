//! What the agents view shows, derived from the stored events.
//!
//! Port of the Compose viewer's `overview()` (`docker-compose/viewer/lib.mjs`): the same
//! grouping, the same `current` / `gone` / `unknown` rule and the same `is_new` rule, with
//! an event's `observed_at` standing in for the `@timestamp` the Elasticsearch sink sets
//! from it. `stats` and `attention` port the page's `renderStats` and `renderAttention`
//! (`viewer/public/app.js`), with every source counted as configured: the app has no way
//! to remove one yet.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use deckard_core::{AGENT_EVENT, MCP_SERVER_EVENT, SCAN_OUTCOME_EVENT};
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::Value;

use crate::{parse_utc, Facts, LocalScanRecord, Result};

/// An agent first reported this recently, by a source that had scanned before, is new.
pub const NEW_DAYS: i64 = 7;
/// How many new agents the attention list names before summing up the rest.
pub const NEW_SHOWN: usize = 5;
/// Scans per source kept as its recent history.
const RECENT_SCANS: usize = 30;
/// A scan's agents are written just after its outcome's timestamp; this much grace keeps
/// a source's first scan from calling its own agents new.
const NEW_GRACE_MS: i64 = 60_000;

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub generated_at: DateTime<Utc>,
    /// One per source and config Deckard reported a scan for, plus sources that sent
    /// agents but never an outcome.
    pub sources: Vec<SourceSummary>,
    /// One per agent: the same `agent.external_id` from the same `source.id`, however many
    /// scans reported it. Sorted by name.
    pub agents: Vec<AgentSummary>,
    /// One per MCP server, grouped the same way. Sorted by name.
    pub mcp_servers: Vec<McpServerSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SourceRef {
    pub id: String,
    pub name: Option<String>,
    pub vendor: Option<String>,
    pub config_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceSummary {
    pub id: String,
    pub name: String,
    pub vendor: Option<String>,
    pub config_name: Option<String>,
    pub scans: u64,
    pub failed_scans: u64,
    pub first_scan_at: Option<DateTime<Utc>>,
    pub last_scan: Option<LastScan>,
    /// When the latest successful scan started (or was reported, without a start time).
    pub last_success_at: Option<DateTime<Utc>>,
    /// Newest first.
    pub recent: Vec<RecentScan>,
}

impl SourceSummary {
    pub fn label(&self) -> String {
        match &self.config_name {
            Some(c) if !c.is_empty() => format!("{} / {c}", self.name),
            _ => self.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LastScan {
    pub at: DateTime<Utc>,
    pub succeeded: Option<bool>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub records_published: Option<u64>,
    pub records_failed: u64,
    pub error: Option<String>,
    pub error_code: Option<String>,
    pub denied_scopes: Vec<Value>,
    pub lookback_hours: Option<f64>,
    pub device_coverage: Option<Value>,
}

impl LastScan {
    pub fn devices_unreadable(&self) -> u64 {
        self.device_coverage
            .as_ref()
            .and_then(|c| c.get("devices_unreadable"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentScan {
    pub at: DateTime<Utc>,
    pub succeeded: Option<bool>,
    pub records_published: Option<u64>,
    pub error_code: Option<String>,
}

/// Whether the agent's source's latest successful scan still reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AgentStatus {
    /// It did.
    Current,
    /// The source scanned successfully since, and it wasn't there.
    Gone,
    /// No successful scan outcome to compare against.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSummary {
    pub external_id: String,
    pub name: String,
    pub source: SourceRef,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// How many agent events reported it: one per scan.
    pub sightings: u64,
    pub status: AgentStatus,
    pub is_new: bool,
    /// The `agent` object of the latest event, as the source sent it.
    pub agent: Value,
}

impl AgentSummary {
    /// The key the app selects an agent by.
    pub fn key(&self) -> (String, String) {
        (self.source.id.clone(), self.external_id.clone())
    }

    pub fn facts(&self) -> Facts {
        Facts::of(&self.external_id, &self.agent)
    }

    pub fn is_current(&self) -> bool {
        self.status != AgentStatus::Gone
    }
}

fn mcp_text<'a>(record: &'a Value, k: &str) -> Option<&'a str> {
    record.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// An `mcp_server` record for a server reached over the network, not run as a local process.
pub(crate) fn mcp_is_remote(record: &Value) -> bool {
    let transport = mcp_text(record, "transport").map(str::to_lowercase);
    matches!(transport.as_deref(), Some("http" | "sse" | "streamable-http" | "streamable_http"))
        || (transport.is_none() && mcp_text(record, "url").is_some())
}

/// An `mcp_server` record for a remote server that takes requests with no authentication.
pub(crate) fn mcp_is_unauthenticated(record: &Value) -> bool {
    mcp_is_remote(record) && mcp_text(record, "auth") == Some("none")
}

/// An MCP server a source reported, with what its record says when it says it.
#[derive(Debug, Clone, Serialize)]
pub struct McpServerSummary {
    pub external_id: String,
    pub name: String,
    pub source: SourceRef,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub sightings: u64,
    pub status: AgentStatus,
    pub is_new: bool,
    /// The `mcp_server` object of the latest event, as the source sent it.
    pub record: Value,
}

impl McpServerSummary {
    pub fn key(&self) -> (String, String) {
        (self.source.id.clone(), self.external_id.clone())
    }

    pub fn is_current(&self) -> bool {
        self.status != AgentStatus::Gone
    }

    fn text(&self, k: &str) -> Option<String> {
        self.record.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
    }

    /// `stdio`, `http` or `sse`, when the record says.
    pub fn transport(&self) -> Option<String> {
        self.text("transport").map(|t| t.to_lowercase())
    }

    pub fn is_remote(&self) -> bool {
        mcp_is_remote(&self.record)
    }

    /// Reached over the network and, by its record, takes requests with no authentication.
    pub fn is_unauthenticated(&self) -> bool {
        mcp_is_unauthenticated(&self.record)
    }

    /// The command it runs, or the URL it's reached at.
    pub fn target(&self) -> Option<String> {
        self.text("url").or_else(|| {
            let cmd = self.text("command")?;
            let args: Vec<String> = self
                .record
                .get("args")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            Some(std::iter::once(cmd).chain(args).collect::<Vec<_>>().join(" "))
        })
    }

    pub fn auth(&self) -> Option<String> {
        self.text("auth")
    }

    /// How the source knew of it: `registered`, `configured`, `observed`…
    pub fn detection(&self) -> Option<String> {
        self.text("detection")
    }

    pub fn runs_on(&self) -> Option<String> {
        self.text("runs_on")
    }

    /// The names of the tools it offers.
    pub fn tools(&self) -> Vec<String> {
        self.record
            .get("tools")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(str::to_string).or_else(|| t.get("name")?.as_str().map(str::to_string)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `external_id`s of the agents that use it, from the same source.
    pub fn used_by(&self) -> Vec<String> {
        self.record
            .get("used_by")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    }
}

/// The figures across the top of the agents view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub current: usize,
    pub new: usize,
    pub gone: usize,
    pub sources: usize,
    pub failing_sources: usize,
    /// Machines the sources' latest scans could not read, when any source reports coverage.
    pub unreadable_machines: Option<u64>,
}

/// One line of "Needs attention", most urgent kinds first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Attention {
    /// This machine's scanner could not run, so nothing new was read.
    LocalScanFailed { error: String, at: DateTime<Utc> },
    /// Parts of this machine the scanner could not look at: `(branch, why)`.
    LocalBlindSpots { blind_spots: Vec<(String, String)> },
    ScanFailing { source: String, error_code: Option<String>, error: Option<String>, at: DateTime<Utc> },
    ScopesRefused { source: String, scopes: usize },
    MachinesUnreadable { source: String, machines: u64 },
    NotDelivered { source: String, records: u64 },
    /// The index into `Overview::agents`.
    NewAgent { agent: usize },
    MoreNew { count: usize },
}

impl Overview {
    /// Keep only the sources the config still has, and their agents: a removed source's
    /// history stays in the store but no longer shows or asks for attention.
    pub fn retain_sources(&mut self, configured: &std::collections::HashSet<String>) {
        self.sources.retain(|s| configured.contains(&s.id));
        self.agents.retain(|a| configured.contains(&a.source.id));
        self.mcp_servers.retain(|m| configured.contains(&m.source.id));
    }

    pub fn stats(&self) -> Stats {
        let coverage: Vec<&LastScan> = self
            .sources
            .iter()
            .filter_map(|s| s.last_scan.as_ref())
            .filter(|l| l.device_coverage.is_some())
            .collect();
        Stats {
            current: self.agents.iter().filter(|a| a.is_current()).count(),
            new: self.agents.iter().filter(|a| a.is_new && a.is_current()).count(),
            gone: self.agents.iter().filter(|a| a.status == AgentStatus::Gone).count(),
            sources: self.sources.len(),
            failing_sources: self
                .sources
                .iter()
                .filter(|s| s.last_scan.as_ref().and_then(|l| l.succeeded) == Some(false))
                .count(),
            unreadable_machines: (!coverage.is_empty())
                .then(|| coverage.iter().map(|l| l.devices_unreadable()).sum()),
        }
    }

    /// What needs attention, given this machine's latest scanner run.
    pub fn attention(&self, local: Option<&LocalScanRecord>) -> Vec<Attention> {
        let mut items = Vec::new();
        if let Some(l) = local {
            if let Some(error) = &l.error {
                items.push(Attention::LocalScanFailed { error: error.clone(), at: l.finished_at });
            } else if !l.blind_spots.is_empty() {
                items.push(Attention::LocalBlindSpots { blind_spots: l.blind_spots.clone() });
            }
        }
        for s in &self.sources {
            let Some(ls) = &s.last_scan else { continue };
            if ls.succeeded == Some(false) {
                items.push(Attention::ScanFailing {
                    source: s.label(),
                    error_code: ls.error_code.clone(),
                    error: ls.error.clone(),
                    at: ls.at,
                });
            }
            if !ls.denied_scopes.is_empty() {
                items.push(Attention::ScopesRefused { source: s.label(), scopes: ls.denied_scopes.len() });
            }
            let unreadable = ls.devices_unreadable();
            if unreadable > 0 {
                items.push(Attention::MachinesUnreadable { source: s.label(), machines: unreadable });
            }
            if ls.records_failed > 0 {
                items.push(Attention::NotDelivered { source: s.label(), records: ls.records_failed });
            }
        }
        let mut fresh: Vec<usize> = (0..self.agents.len())
            .filter(|&i| self.agents[i].is_new && self.agents[i].is_current())
            .collect();
        fresh.sort_by(|&x, &y| self.agents[y].first_seen.cmp(&self.agents[x].first_seen));
        for &i in fresh.iter().take(NEW_SHOWN) {
            items.push(Attention::NewAgent { agent: i });
        }
        if fresh.len() > NEW_SHOWN {
            items.push(Attention::MoreNew { count: fresh.len() - NEW_SHOWN });
        }
        items
    }
}

type SourceKey = (String, Option<String>);

pub(crate) fn build(conn: &Connection, now: DateTime<Utc>) -> Result<Overview> {
    let mut sources = shape_sources(conn)?;
    let mut agents = shape_agents(conn, &sources, now, AGENT_EVENT, "agent")?;
    let mut mcp_servers: Vec<McpServerSummary> = shape_agents(conn, &sources, now, MCP_SERVER_EVENT, "mcp_server")?
        .into_iter()
        .map(|a| McpServerSummary {
            external_id: a.external_id,
            name: a.name,
            source: a.source,
            first_seen: a.first_seen,
            last_seen: a.last_seen,
            sightings: a.sightings,
            status: a.status,
            is_new: a.is_new,
            record: a.agent,
        })
        .collect();
    mcp_servers.sort_by(|x, y| {
        x.name.to_lowercase().cmp(&y.name.to_lowercase()).then_with(|| x.source.id.cmp(&y.source.id))
    });

    // Sources that sent agents but never a scan outcome still belong in the list.
    let mut known: Vec<SourceKey> = sources.iter().map(|s| (s.id.clone(), s.config_name.clone())).collect();
    for a in &agents {
        let key = (a.source.id.clone(), a.source.config_name.clone());
        if known.contains(&key) {
            continue;
        }
        known.push(key);
        sources.push(SourceSummary {
            id: a.source.id.clone(),
            name: a.source.name.clone().unwrap_or_else(|| a.source.id.clone()),
            vendor: a.source.vendor.clone(),
            config_name: a.source.config_name.clone(),
            scans: 0,
            failed_scans: 0,
            first_scan_at: None,
            last_scan: None,
            last_success_at: None,
            recent: Vec::new(),
        });
    }

    agents.sort_by(|x, y| {
        x.name
            .to_lowercase()
            .cmp(&y.name.to_lowercase())
            .then_with(|| x.source.id.cmp(&y.source.id))
            .then_with(|| x.external_id.cmp(&y.external_id))
    });
    Ok(Overview { generated_at: now, sources, agents, mcp_servers })
}

fn shape_sources(conn: &Connection) -> Result<Vec<SourceSummary>> {
    let mut groups = conn.prepare(
        "SELECT source_id, config_name, COUNT(*), SUM(CASE WHEN succeeded = 0 THEN 1 ELSE 0 END), MIN(observed_ms)
         FROM events WHERE event_type = ?1 AND source_id IS NOT NULL
         GROUP BY source_id, config_name ORDER BY source_id, config_name",
    )?;
    let rows: Vec<(String, Option<String>, i64, i64, i64)> = groups
        .query_map([SCAN_OUTCOME_EVENT], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<std::result::Result<_, _>>()?;

    let mut recent_q = conn.prepare(
        "SELECT body, observed_ms FROM events
         WHERE event_type = ?1 AND source_id = ?2 AND config_name IS ?3
         ORDER BY observed_ms DESC, id DESC LIMIT ?4",
    )?;
    let mut ok_q = conn.prepare(
        "SELECT body, observed_ms FROM events
         WHERE event_type = ?1 AND source_id = ?2 AND config_name IS ?3 AND succeeded = 1
         ORDER BY observed_ms DESC, id DESC LIMIT 1",
    )?;

    let mut out = Vec::with_capacity(rows.len());
    for (id, config_name, scans, failed, first_ms) in rows {
        let recent: Vec<(Value, i64)> = recent_q
            .query_map(params![SCAN_OUTCOME_EVENT, id, config_name, RECENT_SCANS as i64], |r| {
                Ok((serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or(Value::Null), r.get(1)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        let ok: Option<(Value, i64)> = ok_q
            .query_map(params![SCAN_OUTCOME_EVENT, id, config_name], |r| {
                Ok((serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or(Value::Null), r.get(1)?))
            })?
            .next()
            .transpose()?;

        let (latest, latest_ms) = recent.first().cloned().unwrap_or((Value::Null, first_ms));
        let outcome = latest.get("outcome").cloned().unwrap_or(Value::Null);
        let src = latest.get("source").cloned().unwrap_or(Value::Null);
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let time = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).and_then(parse_utc);

        out.push(SourceSummary {
            name: text(&src, "name").unwrap_or_else(|| id.clone()),
            vendor: text(&src, "vendor").or_else(|| text(&outcome, "vendor")),
            id,
            config_name,
            scans: scans as u64,
            failed_scans: failed as u64,
            first_scan_at: DateTime::from_timestamp_millis(first_ms),
            last_scan: Some(LastScan {
                at: DateTime::from_timestamp_millis(latest_ms).unwrap_or_default(),
                succeeded: outcome.get("succeeded").and_then(Value::as_bool),
                started_at: time(&outcome, "started_at"),
                finished_at: time(&outcome, "finished_at"),
                records_published: outcome.get("records_published").and_then(Value::as_u64),
                records_failed: outcome.get("records_failed").and_then(Value::as_u64).unwrap_or(0),
                error: text(&outcome, "error"),
                error_code: text(&outcome, "error_code"),
                denied_scopes: outcome.get("denied_scopes").and_then(Value::as_array).cloned().unwrap_or_default(),
                lookback_hours: outcome.get("lookback_hours").and_then(Value::as_f64),
                device_coverage: outcome.get("device_coverage").filter(|v| !v.is_null()).cloned(),
            }),
            last_success_at: ok.map(|(body, ms)| {
                body.pointer("/outcome/started_at")
                    .and_then(Value::as_str)
                    .and_then(parse_utc)
                    .unwrap_or_else(|| DateTime::from_timestamp_millis(ms).unwrap_or_default())
            }),
            recent: recent
                .iter()
                .map(|(body, ms)| RecentScan {
                    at: DateTime::from_timestamp_millis(*ms).unwrap_or_default(),
                    succeeded: body.pointer("/outcome/succeeded").and_then(Value::as_bool),
                    records_published: body.pointer("/outcome/records_published").and_then(Value::as_u64),
                    error_code: body.pointer("/outcome/error_code").and_then(Value::as_str).map(str::to_string),
                })
                .collect(),
        });
    }
    Ok(out)
}

/// One summary per thing (agent or MCP server) each source reported, from events of
/// `event_type` whose record is under `body_key`.
fn shape_agents(
    conn: &Connection,
    sources: &[SourceSummary],
    now: DateTime<Utc>,
    event_type: &str,
    body_key: &str,
) -> Result<Vec<AgentSummary>> {
    let last_ok: HashMap<SourceKey, Option<i64>> = sources
        .iter()
        .map(|s| ((s.id.clone(), s.config_name.clone()), s.last_success_at.map(|t| t.timestamp_millis())))
        .collect();
    let first_scan: HashMap<SourceKey, Option<i64>> = sources
        .iter()
        .map(|s| ((s.id.clone(), s.config_name.clone()), s.first_scan_at.map(|t| t.timestamp_millis())))
        .collect();

    let mut stmt = conn.prepare(
        "SELECT e.source_id, e.external_id, MIN(e.observed_ms), MAX(e.observed_ms), COUNT(*),
                (SELECT body FROM events l
                 WHERE l.event_type = e.event_type AND l.source_id = e.source_id AND l.external_id = e.external_id
                 ORDER BY l.observed_ms DESC, l.id DESC LIMIT 1)
         FROM events e
         WHERE e.event_type = ?1 AND e.source_id IS NOT NULL AND e.external_id IS NOT NULL
         GROUP BY e.source_id, e.external_id",
    )?;
    let rows = stmt.query_map([event_type], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (source_id, external_id, first, last, count, body) = row?;
        let hit: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let agent = hit.get(body_key).cloned().unwrap_or(Value::Null);
        let src = hit.get("source").cloned().unwrap_or(Value::Null);
        let text = |k: &str| src.get(k).and_then(Value::as_str).map(str::to_string);
        let source = SourceRef { id: source_id, name: text("name"), vendor: text("vendor"), config_name: text("config_name") };
        let key = (source.id.clone(), source.config_name.clone());

        let status = match last_ok.get(&key).copied().flatten() {
            Some(ok_at) if last >= ok_at => AgentStatus::Current,
            Some(_) => AgentStatus::Gone,
            None => AgentStatus::Unknown,
        };
        let is_new = match first_scan.get(&key).copied().flatten() {
            Some(scanned_before) => {
                first > scanned_before + NEW_GRACE_MS
                    && now.timestamp_millis() - first < Duration::days(NEW_DAYS).num_milliseconds()
            }
            None => false,
        };
        out.push(AgentSummary {
            name: agent.get("name").and_then(Value::as_str).unwrap_or(&external_id).to_string(),
            external_id,
            source,
            first_seen: DateTime::from_timestamp_millis(first).unwrap_or_default(),
            last_seen: DateTime::from_timestamp_millis(last).unwrap_or_default(),
            sightings: count as u64,
            status,
            is_new,
            agent,
        });
    }
    Ok(out)
}
