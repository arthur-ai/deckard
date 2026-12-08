//! The store derives what the Compose viewer derives from Elasticsearch: first and last
//! seen, whether the latest successful scan still reports an agent, what's new, scan
//! health and blind spots. Events are in the engine's shape (`docs/events.md`);
//! `fixtures/engine-local-scan.json` is one the engine image's `local` source sent,
//! with the machine and person it came from replaced.

use chrono::{DateTime, Duration, Utc};
use deckard_core::Sink;
use deckard_store::{AgentStatus, Attention, LocalScanRecord, Store};
use serde_json::{json, Value};

const SRC: &str = "72919bbd-d63e-5fee-8d96-4395505538bd";

fn t(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

fn source() -> Value {
    json!({"id": SRC, "name": "this-machine", "vendor": "local", "config_name": "inventory"})
}

fn agent(id: &str, name: &str, at: DateTime<Utc>) -> Value {
    json!({
        "event_type": "arthur.discovery.agent",
        "schema_version": 1,
        "observed_at": iso(at),
        "source": source(),
        "agent": {
            "external_id": format!("dev:{id}"),
            "name": name,
            "runs_on": "endpoint",
            "platform": "linux",
            "creation_source": {
                "type": "ENDPOINT",
                "address": {"instance": "dev", "resource_id": format!("/home/alex/.{id}/")},
                "observations": {"install_path": format!("~/.{id}/"), "host_name": "test-host", "classification": "Coding agent"}
            }
        }
    })
}

fn outcome(started: DateTime<Utc>, succeeded: bool, published: u64) -> Value {
    let finished = started + Duration::seconds(1);
    json!({
        "event_type": "arthur.discovery.scan_outcome",
        "schema_version": 1,
        "observed_at": iso(finished),
        "source": source(),
        "outcome": {
            "vendor": "local",
            "started_at": iso(started),
            "finished_at": iso(finished),
            "records_published": published,
            "records_failed": 0,
            "error": if succeeded { Value::Null } else { json!("LocalInventoryError: no inventory.json") },
            "error_code": if succeeded { Value::Null } else { json!("configuration_error") },
            "denied_scopes": [],
            "device_coverage": {"devices_read": 1, "devices_unreadable": 0},
            "succeeded": succeeded
        }
    })
}

/// One scan as the engine sends it: its agents (observed just after it started), then
/// its outcome.
fn scan(store: &mut Store, started: DateTime<Utc>, agents: &[(&str, &str)]) {
    let mut events: Vec<Value> = agents
        .iter()
        .map(|(id, name)| agent(id, name, started + Duration::milliseconds(200)))
        .collect();
    events.push(outcome(started, true, agents.len() as u64));
    store.publish(&events).unwrap();
}

fn find<'a>(o: &'a deckard_store::Overview, id: &str) -> &'a deckard_store::AgentSummary {
    o.agents.iter().find(|a| a.external_id == format!("dev:{id}")).unwrap()
}

#[test]
fn the_engines_own_events_are_read() {
    let events: Vec<Value> = serde_json::from_str(include_str!("fixtures/engine-local-scan.json")).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store.publish(&events).unwrap();
    let o = store.overview(t("2026-12-05T07:00:00Z")).unwrap();

    assert_eq!(o.sources.len(), 1);
    let s = &o.sources[0];
    assert_eq!((s.name.as_str(), s.vendor.as_deref(), s.config_name.as_deref()), ("this-machine", Some("local"), Some("inventory")));
    assert_eq!((s.scans, s.failed_scans), (1, 0));
    let ls = s.last_scan.as_ref().unwrap();
    assert_eq!(ls.succeeded, Some(true));
    assert_eq!(ls.records_published, Some(6));
    assert_eq!(ls.devices_unreadable(), 0);
    assert_eq!(s.last_success_at, Some(t("2026-12-05T06:40:12.036788+00:00")));

    assert_eq!(o.agents.len(), 2);
    let names: Vec<&str> = o.agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Claude Code", "Claude in Chrome"]);
    for a in &o.agents {
        assert_eq!(a.status, AgentStatus::Current, "{}", a.name);
        assert!(!a.is_new, "a source's first scan calls nothing new");
        assert_eq!(a.sightings, 1);
    }

    let f = o.agents[0].facts();
    assert_eq!(f.kind.as_deref(), Some("Coding agent"));
    assert_eq!(f.where_, "~/.claude/");
    assert_eq!(f.where_sub, "test-host");
    assert_eq!(f.runs_on_label().as_deref(), Some("Endpoint"));
    assert_eq!(f.account, None, "an endpoint's instance is its device ID, not an account");
    assert_eq!(f.resource.as_deref(), Some("/home/alex/.claude/"));

    let chrome = o.agents[1].facts();
    assert_eq!(chrome.kind.as_deref(), Some("Browser agent"));
    assert_eq!(chrome.version.as_deref(), Some("1.0.110"));
    assert!(chrome.permissions.contains(&"debugger".to_string()));
    assert_eq!(chrome.where_, "~/.config/chromium/Profile 1");
}

#[test]
fn first_and_last_seen_span_every_scan_that_reported_it() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    for d in 0..3 {
        scan(&mut store, t0 + Duration::days(d), &[("claude", "Claude Code")]);
    }
    let o = store.overview(t0 + Duration::days(3)).unwrap();
    let a = find(&o, "claude");
    assert_eq!(a.first_seen, t0 + Duration::milliseconds(200));
    assert_eq!(a.last_seen, t0 + Duration::days(2) + Duration::milliseconds(200));
    assert_eq!(a.sightings, 3);
    assert_eq!(o.sources[0].scans, 3);

    let s = store.sightings(SRC, "dev:claude").unwrap();
    assert_eq!(s.total, 3);
    assert_eq!(s.times.first().copied(), Some(a.last_seen), "newest first");
}

#[test]
fn an_agent_the_latest_successful_scan_left_out_is_gone() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    scan(&mut store, t0, &[("claude", "Claude Code"), ("codex", "Codex CLI")]);
    scan(&mut store, t0 + Duration::hours(1), &[("claude", "Claude Code")]);
    let o = store.overview(t0 + Duration::hours(2)).unwrap();
    assert_eq!(find(&o, "claude").status, AgentStatus::Current);
    assert_eq!(find(&o, "codex").status, AgentStatus::Gone);
    assert_eq!(o.stats().current, 1);
    assert_eq!(o.stats().gone, 1);
}

#[test]
fn a_failed_scan_does_not_make_agents_gone() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    scan(&mut store, t0, &[("claude", "Claude Code")]);
    store.publish(&[outcome(t0 + Duration::hours(1), false, 0)]).unwrap();
    let o = store.overview(t0 + Duration::hours(2)).unwrap();
    assert_eq!(find(&o, "claude").status, AgentStatus::Current);
    let s = &o.sources[0];
    assert_eq!((s.scans, s.failed_scans), (2, 1));
    assert_eq!(s.last_scan.as_ref().unwrap().succeeded, Some(false));
    assert_eq!(s.last_success_at, Some(t0), "the last success is still the first scan");
    assert_eq!(s.recent.len(), 2);
    assert_eq!(s.recent[0].succeeded, Some(false), "newest first");
    assert_eq!(o.stats().failing_sources, 1);
    assert!(matches!(
        &o.attention(None)[..],
        [Attention::ScanFailing { error_code: Some(c), .. }] if c == "configuration_error"
    ));
}

#[test]
fn without_a_successful_outcome_status_is_unknown() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    // Agents with no outcome at all (emit_scan_outcomes off), then only a failure.
    store.publish(&[agent("claude", "Claude Code", t0)]).unwrap();
    let o = store.overview(t0).unwrap();
    assert_eq!(find(&o, "claude").status, AgentStatus::Unknown);
    assert_eq!(o.sources.len(), 1, "a source that never sent an outcome is still listed");
    assert_eq!(o.sources[0].scans, 0);
    assert!(o.sources[0].last_scan.is_none());

    store.publish(&[outcome(t0 + Duration::minutes(5), false, 0)]).unwrap();
    let o = store.overview(t0).unwrap();
    assert_eq!(find(&o, "claude").status, AgentStatus::Unknown);
}

#[test]
fn new_means_first_reported_within_a_week_by_a_source_that_had_scanned_before() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    scan(&mut store, t0, &[("claude", "Claude Code")]);
    // Within the minute's grace: still the first scan's.
    scan(&mut store, t0 + Duration::seconds(30), &[("claude", "Claude Code"), ("pi", "Pi")]);
    scan(&mut store, t0 + Duration::hours(1), &[("claude", "Claude Code"), ("pi", "Pi"), ("codex", "Codex CLI")]);

    let o = store.overview(t0 + Duration::hours(2)).unwrap();
    assert!(!find(&o, "claude").is_new, "found by the first scan");
    assert!(!find(&o, "pi").is_new, "within the first scan's grace");
    assert!(find(&o, "codex").is_new);
    assert_eq!(o.stats().new, 1);
    let attention = o.attention(None);
    assert_eq!(attention.len(), 1);
    match &attention[0] {
        Attention::NewAgent { agent } => assert_eq!(o.agents[*agent].name, "Codex CLI"),
        other => panic!("{other:?}"),
    }

    let later = store.overview(t0 + Duration::days(8)).unwrap();
    assert!(!find(&later, "codex").is_new, "a week later it isn't new");
}

#[test]
fn attention_names_five_new_agents_then_counts_the_rest() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    scan(&mut store, t0, &[]);
    let ids: Vec<String> = (0..8).map(|i| format!("a{i}")).collect();
    let later: Vec<(&str, &str)> = ids.iter().map(|i| (i.as_str(), i.as_str())).collect();
    scan(&mut store, t0 + Duration::hours(1), &later);
    let o = store.overview(t0 + Duration::hours(2)).unwrap();
    let a = o.attention(None);
    assert_eq!(a.iter().filter(|x| matches!(x, Attention::NewAgent { .. })).count(), 5);
    assert_eq!(a.last(), Some(&Attention::MoreNew { count: 3 }));
}

#[test]
fn the_scanners_blind_spots_and_failures_need_attention() {
    let store = Store::open_in_memory().unwrap();
    let o = store.overview(Utc::now()).unwrap();
    let at = t("2026-12-01T09:00:00Z");
    let degraded = LocalScanRecord {
        started_at: at,
        finished_at: at,
        state: "degraded".into(),
        rows: Some(600),
        blind_spots: vec![("containers".into(), "timeout:6".into())],
        error: None,
    };
    assert_eq!(
        o.attention(Some(&degraded)),
        vec![Attention::LocalBlindSpots { blind_spots: vec![("containers".into(), "timeout:6".into())] }]
    );
    let failed = LocalScanRecord { state: "failed".into(), error: Some("the scan failed".into()), ..degraded };
    assert!(matches!(&failed_attention(&o, &failed)[..], [Attention::LocalScanFailed { .. }]));
}

fn failed_attention(o: &deckard_store::Overview, l: &LocalScanRecord) -> Vec<Attention> {
    o.attention(Some(l))
}

#[test]
fn refused_scopes_and_unreadable_machines_need_attention() {
    let mut store = Store::open_in_memory().unwrap();
    let mut o = outcome(t("2026-12-01T09:00:00Z"), true, 0);
    o["outcome"]["denied_scopes"] = json!([{"scope": "projects/x"}, {"scope": "projects/y"}]);
    o["outcome"]["device_coverage"] = json!({"devices_read": 3, "devices_unreadable": 2});
    store.publish(&[o]).unwrap();
    let ov = store.overview(Utc::now()).unwrap();
    assert_eq!(ov.stats().unreadable_machines, Some(2));
    let a = ov.attention(None);
    assert!(a.contains(&Attention::ScopesRefused { source: "this-machine / inventory".into(), scopes: 2 }));
    assert!(a.contains(&Attention::MachinesUnreadable { source: "this-machine / inventory".into(), machines: 2 }));
}

#[test]
fn the_inventory_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deckard.db");
    let t0 = t("2026-12-01T09:00:00Z");
    {
        let mut store = Store::open(&path).unwrap();
        scan(&mut store, t0, &[("claude", "Claude Code")]);
        store
            .record_local_scan(&LocalScanRecord {
                started_at: t0,
                finished_at: t0 + Duration::seconds(7),
                state: "ok".into(),
                rows: Some(835),
                blind_spots: vec![],
                error: None,
            })
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.event_count().unwrap(), 2);
    assert_eq!(store.events_of("arthur.discovery.agent").unwrap()[0]["agent"]["name"], "Claude Code");
    let l = store.last_local_scan().unwrap().unwrap();
    assert_eq!((l.state.as_str(), l.rows), ("ok", Some(835)));
    assert_eq!(store.overview(t0).unwrap().agents.len(), 1);
}

#[test]
fn tilde_shortens_home_folders_only() {
    use deckard_store::tilde;
    assert_eq!(tilde("/home/alex/.claude/"), "~/.claude/");
    assert_eq!(tilde("/Users/alex/Library/x"), "~/Library/x");
    assert_eq!(tilde("/opt/tool"), "/opt/tool");
    assert_eq!(tilde("/home/"), "/home/");
}

#[test]
fn a_cloud_agent_is_where_its_account_and_region_are() {
    let agent = json!({
        "runs_on": "gcp",
        "creation_source": {
            "type": "CLOUD",
            "address": {"instance": "acme-prod", "scope": "us-central1", "resource_id": "projects/1/locations/us-central1/reasoningEngines/9"},
            "observations": {"classification": "Vertex Agent Engine"}
        }
    });
    let f = deckard_store::Facts::of("x", &agent);
    assert_eq!(f.where_, "acme-prod / us-central1");
    assert_eq!(f.where_sub, "projects/1/locations/us-central1/reasoningEngines/9");
    assert_eq!(f.account.as_deref(), Some("acme-prod"));
    assert_eq!(f.runs_on_label().as_deref(), Some("GCP"));
}

#[test]
fn mcp_servers_are_summarized_like_agents_and_say_what_their_records_say() {
    let mut store = Store::open_in_memory().unwrap();
    let t0 = t("2026-12-01T09:00:00Z");
    let server = |at: DateTime<Utc>, record: Value| {
        json!({
            "event_type": "arthur.discovery.mcp_server",
            "schema_version": 1,
            "observed_at": iso(at),
            "source": source(),
            "mcp_server": record,
        })
    };
    store.publish(&[outcome(t0, true, 1)]).unwrap();
    store
        .publish(&[
            server(t0 + Duration::milliseconds(200), json!({"external_id": "gh", "name": "github", "detection": "registered"})),
            outcome(t0 + Duration::days(1), true, 2),
            server(
                t0 + Duration::days(1) + Duration::milliseconds(200),
                json!({
                    "external_id": "gh", "name": "github", "transport": "HTTP",
                    "url": "https://api.githubcopilot.com/mcp/", "tools": [{"name": "create_issue"}, "search_code"],
                    "used_by": ["dev:claude"]
                }),
            ),
            server(
                t0 + Duration::days(1) + Duration::milliseconds(200),
                json!({"external_id": "fs", "name": "filesystem", "command": "npx", "args": ["-y", "server-filesystem", "/tmp"]}),
            ),
        ])
        .unwrap();
    let o = store.overview(t0 + Duration::days(1) + Duration::hours(1)).unwrap();
    assert_eq!(o.mcp_servers.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["filesystem", "github"]);
    let gh = &o.mcp_servers[1];
    assert_eq!((gh.sightings, gh.status, gh.is_new), (2, AgentStatus::Current, false));
    assert_eq!(gh.transport().as_deref(), Some("http"));
    assert!(gh.is_remote());
    assert_eq!(gh.tools(), ["create_issue", "search_code"]);
    assert_eq!(gh.used_by(), ["dev:claude"]);
    let fs = &o.mcp_servers[0];
    assert!(fs.is_new, "the second scan found it");
    assert!(!fs.is_remote());
    assert_eq!(fs.target().as_deref(), Some("npx -y server-filesystem /tmp"));
    assert!(o.agents.is_empty(), "servers aren't agents");
}
