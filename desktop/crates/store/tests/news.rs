//! What a finished scan means for notifications: a source's first scan is its baseline,
//! later scans report only agents the source never reported before.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use deckard_core::Sink;
use deckard_store::Store;
use serde_json::{json, Value};

fn source(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name, "vendor": "aws_bedrock", "config_name": "default"})
}

fn agent(src: &Value, id: &str, name: &str, at: DateTime<Utc>) -> Value {
    json!({
        "event_type": "arthur.discovery.agent", "schema_version": 1,
        "observed_at": at.to_rfc3339(), "source": src,
        "agent": {"external_id": id, "name": name}
    })
}

fn outcome(src: &Value, started: DateTime<Utc>, succeeded: bool) -> Value {
    let finished = started + Duration::seconds(2);
    json!({
        "event_type": "arthur.discovery.scan_outcome", "schema_version": 1,
        "observed_at": finished.to_rfc3339(), "source": src,
        "outcome": {
            "started_at": started.to_rfc3339(), "finished_at": finished.to_rfc3339(),
            "succeeded": succeeded,
            "error": if succeeded { Value::Null } else { json!("BedrockError: denied") },
            "denied_scopes": if succeeded { json!([{"scope": "us-west-2"}]) } else { json!([]) },
        }
    })
}

/// Publish one scan: its agents a second in, then its outcome. Returns the outcome.
fn scan(store: &mut Store, src: &Value, at: DateTime<Utc>, agents: &[(&str, &str)], ok: bool) -> Value {
    let events: Vec<Value> = agents.iter().map(|(id, n)| agent(src, id, n, at + Duration::seconds(1))).collect();
    store.publish(&events).unwrap();
    let o = outcome(src, at, ok);
    store.publish(std::slice::from_ref(&o)).unwrap();
    o
}

#[test]
fn the_first_scan_is_a_baseline_and_later_ones_name_only_what_is_new() {
    let mut store = Store::open_in_memory().unwrap();
    let src = source("s1", "aws-prod");
    let t0 = Utc::now() - Duration::hours(3);

    let first = scan(&mut store, &src, t0, &[("a1", "support-triage"), ("a2", "invoice-bot")], true);
    let news = store.scan_news(&first).unwrap().unwrap();
    assert!(news.baseline, "{news:?}");
    assert_eq!(news.agents_reported, 2);
    assert_eq!(news.new_agents.len(), 2, "everything is first seen in a baseline");
    assert_eq!(news.source_name, "aws-prod");
    assert_eq!(news.denied_scopes, 1);

    let second = scan(&mut store, &src, t0 + Duration::hours(1), &[("a1", "support-triage"), ("a2", "invoice-bot")], true);
    let news = store.scan_news(&second).unwrap().unwrap();
    assert!(!news.baseline);
    assert!(news.new_agents.is_empty());

    let third = scan(
        &mut store,
        &src,
        t0 + Duration::hours(2),
        &[("a1", "support-triage"), ("a3", "rag-assistant"), ("a2", "invoice-bot")],
        true,
    );
    let news = store.scan_news(&third).unwrap().unwrap();
    assert!(!news.baseline);
    assert_eq!(news.new_agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["rag-assistant"]);
    assert_eq!(news.new_agents[0].external_id, "a3");
}

fn mcp(src: &Value, id: &str, name: &str, record: Value, at: DateTime<Utc>) -> Value {
    let mut r = record;
    r["external_id"] = json!(id);
    r["name"] = json!(name);
    json!({
        "event_type": "arthur.discovery.mcp_server", "schema_version": 1,
        "observed_at": at.to_rfc3339(), "source": src, "mcp_server": r
    })
}

#[test]
fn new_mcp_servers_are_news_too_unauthenticated_ones_first() {
    let mut store = Store::open_in_memory().unwrap();
    let src = source("local", "this-machine");
    let t0 = Utc::now() - Duration::hours(3);
    let fs = || json!({"transport": "stdio", "command": "npx", "args": ["server-filesystem"]});

    store.publish(&[mcp(&src, "m1", "filesystem", fs(), t0 + Duration::seconds(1))]).unwrap();
    let o = outcome(&src, t0, true);
    store.publish(std::slice::from_ref(&o)).unwrap();
    assert!(store.scan_news(&o).unwrap().unwrap().baseline);

    let t1 = t0 + Duration::hours(1);
    store
        .publish(&[
            mcp(&src, "m1", "filesystem", fs(), t1 + Duration::seconds(1)),
            mcp(&src, "m2", "github", json!({"transport": "http", "url": "https://api.example/mcp", "auth": "oauth"}), t1 + Duration::seconds(1)),
            mcp(&src, "m3", "scratch-tools", json!({"transport": "sse", "url": "http://10.0.0.5:8080/sse", "auth": "none"}), t1 + Duration::seconds(1)),
        ])
        .unwrap();
    let o = outcome(&src, t1, true);
    store.publish(std::slice::from_ref(&o)).unwrap();
    let news = store.scan_news(&o).unwrap().unwrap();
    assert!(news.new_agents.is_empty());
    let got: Vec<(&str, bool)> = news.new_mcp_servers.iter().map(|m| (m.name.as_str(), m.unauthenticated)).collect();
    assert_eq!(got, [("scratch-tools", true), ("github", false)]);
    assert_eq!(news.new_mcp_servers[0].external_id, "m3");
}

#[test]
fn a_failed_scan_is_no_baseline_and_the_next_success_is() {
    let mut store = Store::open_in_memory().unwrap();
    let src = source("s2", "aws-dev");
    let t0 = Utc::now() - Duration::hours(2);
    let failed = scan(&mut store, &src, t0, &[], false);
    let news = store.scan_news(&failed).unwrap().unwrap();
    assert!(!news.succeeded && !news.baseline);
    assert_eq!(news.error.as_deref(), Some("BedrockError: denied"));

    let ok = scan(&mut store, &src, t0 + Duration::hours(1), &[("b1", "ops-copilot")], true);
    assert!(store.scan_news(&ok).unwrap().unwrap().baseline);
}

#[test]
fn an_agent_one_source_knows_is_still_new_to_another() {
    let mut store = Store::open_in_memory().unwrap();
    let (s1, s2) = (source("s1", "one"), source("s2", "two"));
    let t0 = Utc::now() - Duration::hours(3);
    scan(&mut store, &s1, t0, &[("x", "shared")], true);
    scan(&mut store, &s2, t0, &[], true);
    let o = scan(&mut store, &s2, t0 + Duration::hours(1), &[("x", "shared")], true);
    assert_eq!(store.scan_news(&o).unwrap().unwrap().new_agents.len(), 1);
}

#[test]
fn a_removed_source_drops_out_of_the_overview() {
    let mut store = Store::open_in_memory().unwrap();
    let (s1, s2) = (source("s1", "kept"), source("s2", "removed"));
    let t0 = Utc::now() - Duration::hours(1);
    scan(&mut store, &s1, t0, &[("k", "kept-agent")], true);
    scan(&mut store, &s2, t0, &[("r", "removed-agent")], false);
    let mut o = store.overview(Utc::now()).unwrap();
    assert_eq!(o.sources.len(), 2);
    o.retain_sources(&HashSet::from(["s1".to_string()]));
    assert_eq!(o.sources.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["kept"]);
    assert_eq!(o.agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["kept-agent"]);
    assert!(o.attention(None).iter().all(|a| !format!("{a:?}").contains("removed")));
}
