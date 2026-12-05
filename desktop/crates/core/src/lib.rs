//! Deckard's event contract, shared by every crate.
//!
//! An event is the JSON object the engine sends to a destination (see `docs/events.md`):
//! one per agent or MCP server found, and one `scan_outcome` per scan. Connectors produce
//! them, sinks consume them. The local store is a sink like Elasticsearch or a webhook.
//!
//! M1 CONTRACT: `Event`, `Sink` and the event-type constants are what `store` and `app`
//! build on. Change them only with every caller.

pub mod ambient;
pub mod config;
pub mod coverage;
pub mod py;
pub mod pyjson;
pub mod registry;
pub mod scan;
pub mod schedule;
pub mod secrets;
pub mod sources;
pub mod time;
pub mod webhook;

pub const AGENT_EVENT: &str = "arthur.discovery.agent";
pub const MCP_SERVER_EVENT: &str = "arthur.discovery.mcp_server";
pub const SCAN_OUTCOME_EVENT: &str = "arthur.discovery.scan_outcome";

/// One event, in the exact JSON shape the engine sends.
pub type Event = serde_json::Value;

/// Where events go. A scan publishes its records in batches, then its outcome.
pub trait Sink: Send {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError>;
}

/// A destination refused or could not take a batch. The message names the destination
/// and never carries a credential.
#[derive(Debug, Clone)]
pub struct SinkError(pub String);

impl std::fmt::Display for SinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SinkError {}
