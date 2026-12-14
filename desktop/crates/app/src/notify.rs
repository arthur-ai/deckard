//! What a finished scan tells the user: OS notifications, and a line in the window.
//!
//! - New agents: an agent its source never reported before. One notification per scan
//!   ("3 new AI agents in aws-prod"); clicking it opens the first of them.
//! - New MCP servers, the same way, in a notification of their own. When any of them takes
//!   requests with no authentication, the notification leads with those, and clicking it
//!   opens the first of them.
//! - A source's first successful scan is its baseline: no notification, just a summary in
//!   the window ("Found 6 AI agents on this computer").
//! - Failing scans and blind spots notify only when the user turns them on.

use deckard_store::{LocalScanRecord, ScanNews};
use serde::{Deserialize, Serialize};

use crate::paths::Settings;
use crate::pipeline;

/// One OS notification. `tag` says what clicking it opens; see [`Click`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub tag: String,
    pub title: String,
    pub body: String,
}

/// What clicking a notification opens, carried in its tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Click {
    Agent { source_id: String, external_id: String },
    McpServer { source_id: String, external_id: String },
    Source { source_id: String },
}

impl Click {
    pub fn tag(&self) -> String {
        serde_json::to_string(self).expect("serializable")
    }

    pub fn parse(tag: &str) -> Option<Self> {
        serde_json::from_str(tag).ok()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decision {
    pub alerts: Vec<Alert>,
    /// A line for the window, when it's open.
    pub summary: Option<String>,
}

/// How a source is named to the user.
pub fn source_label(news: &ScanNews) -> String {
    if news.source_id == pipeline::source_id() {
        "this computer".into()
    } else {
        news.source_name.clone()
    }
}

fn agents(n: usize) -> String {
    if n == 1 { "1 AI agent".into() } else { format!("{n} AI agents") }
}

/// Names, the first few, then how many more.
fn names<'a>(all: impl ExactSizeIterator<Item = &'a str>) -> String {
    const SHOWN: usize = 5;
    let n = all.len();
    let mut out: Vec<String> = all.take(SHOWN).map(str::to_string).collect();
    if n > SHOWN {
        out.push(format!("and {} more", n - SHOWN));
    }
    out.join(", ")
}

fn agent_names(news: &ScanNews) -> String {
    names(news.new_agents.iter().map(|a| a.name.as_str()))
}

/// The notification for a scan's new MCP servers. Unauthenticated ones lead: the title
/// counts them and the body names them first.
fn mcp_alert(news: &ScanNews, place: &str) -> Option<Alert> {
    let first = news.new_mcp_servers.first()?;
    let n = news.new_mcp_servers.len();
    let open = news.new_mcp_servers.iter().filter(|m| m.unauthenticated).count();
    let title = match (open, n) {
        (0, 1) => format!("New MCP server {place}"),
        (0, _) => format!("{n} new MCP servers {place}"),
        (1, _) => format!("New MCP server with no authentication {place}"),
        (_, _) => format!("{open} new MCP servers with no authentication {place}"),
    };
    let mut body = names(news.new_mcp_servers.iter().map(|m| m.name.as_str()));
    if open > 0 {
        body = format!("{body}. Anyone who can reach {} can use {}.", if open == 1 { "it" } else { "them" }, if open == 1 { "it" } else { "them" });
    }
    Some(Alert {
        tag: Click::McpServer { source_id: news.source_id.clone(), external_id: first.external_id.clone() }.tag(),
        title,
        body,
    })
}

/// What to tell the user about one finished scan. `local` is this machine's latest
/// scanner run, for the `local` source's blind spots.
pub fn decide(news: &ScanNews, local: Option<&LocalScanRecord>, settings: &Settings) -> Decision {
    let label = source_label(news);
    let is_local = news.source_id == pipeline::source_id();
    let mut d = Decision::default();

    if !news.succeeded {
        d.summary = Some(format!(
            "The scan of {label} failed{}",
            news.error.as_deref().map(|e| format!(": {e}")).unwrap_or_default()
        ));
        if settings.notify_failing_scans {
            d.alerts.push(Alert {
                tag: Click::Source { source_id: news.source_id.clone() }.tag(),
                title: format!("Deckard couldn't scan {label}"),
                body: news.error.clone().unwrap_or_else(|| "The scan failed.".into()),
            });
        }
        return d;
    }

    if news.baseline {
        d.summary = Some(if is_local {
            format!("Found {} on this computer", agents(news.agents_reported as usize))
        } else {
            format!("Found {} in {label}", agents(news.agents_reported as usize))
        });
    } else {
        let place = if is_local { "on this computer".to_string() } else { format!("in {label}") };
        let mut lines = Vec::new();
        if !news.new_agents.is_empty() {
            let n = news.new_agents.len();
            let title = if n == 1 { format!("New AI agent {place}") } else { format!("{n} new AI agents {place}") };
            lines.push(format!("{title}: {}", agent_names(news)));
            if settings.notify_new_agents {
                let first = &news.new_agents[0];
                d.alerts.push(Alert {
                    tag: Click::Agent { source_id: news.source_id.clone(), external_id: first.external_id.clone() }.tag(),
                    title,
                    body: agent_names(news),
                });
            }
        }
        if let Some(alert) = mcp_alert(news, &place) {
            lines.push(format!("{}: {}", alert.title, names(news.new_mcp_servers.iter().map(|m| m.name.as_str()))));
            if settings.notify_new_mcp_servers {
                d.alerts.push(alert);
            }
        }
        if !lines.is_empty() {
            d.summary = Some(lines.join("; "));
        }
    }

    let local_blind = if is_local { local.map_or(0, |l| l.blind_spots.len()) } else { 0 };
    if settings.notify_blind_spots && (news.denied_scopes > 0 || news.devices_unreadable > 0 || local_blind > 0) {
        let mut parts = Vec::new();
        if news.denied_scopes > 0 {
            parts.push(format!("{} refused", plural(news.denied_scopes, "scope", "scopes")));
        }
        if news.devices_unreadable > 0 {
            parts.push(format!("{} unreadable", plural(news.devices_unreadable as usize, "machine", "machines")));
        }
        if local_blind > 0 {
            let l = local.expect("counted from it");
            parts.push(format!(
                "couldn't look at {}",
                l.blind_spots.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        d.alerts.push(Alert {
            tag: Click::Source { source_id: news.source_id.clone() }.tag(),
            title: format!("Deckard couldn't see all of {label}"),
            body: parts.join("; "),
        });
    }
    d
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckard_store::{NewAgent, NewMcpServer};

    fn news(baseline: bool, new: &[&str]) -> ScanNews {
        ScanNews {
            source_id: "s1".into(),
            source_name: "aws-prod".into(),
            config_name: "default".into(),
            succeeded: true,
            baseline,
            new_agents: new
                .iter()
                .map(|n| NewAgent { external_id: format!("id-{n}"), name: n.to_string() })
                .collect(),
            new_mcp_servers: Vec::new(),
            agents_reported: 4,
            error: None,
            denied_scopes: 0,
            devices_unreadable: 0,
        }
    }

    #[test]
    fn a_baseline_is_summarised_not_alerted() {
        let d = decide(&news(true, &["a", "b", "c", "d"]), None, &Settings::default());
        assert!(d.alerts.is_empty());
        assert_eq!(d.summary.as_deref(), Some("Found 4 AI agents in aws-prod"));
    }

    #[test]
    fn one_notification_per_scan_and_it_opens_the_first_new_agent() {
        let d = decide(&news(false, &["invoice-bot", "rag-assistant", "triage"]), None, &Settings::default());
        assert_eq!(d.alerts.len(), 1);
        let a = &d.alerts[0];
        assert_eq!(a.title, "3 new AI agents in aws-prod");
        assert_eq!(a.body, "invoice-bot, rag-assistant, triage");
        assert_eq!(
            Click::parse(&a.tag),
            Some(Click::Agent { source_id: "s1".into(), external_id: "id-invoice-bot".into() })
        );
    }

    #[test]
    fn one_new_agent_is_named_in_the_title_and_long_lists_are_cut() {
        let d = decide(&news(false, &["x"]), None, &Settings::default());
        assert_eq!(d.alerts[0].title, "New AI agent in aws-prod");
        let many: Vec<String> = (0..8).map(|i| format!("a{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let d = decide(&news(false, &refs), None, &Settings::default());
        assert!(d.alerts[0].body.ends_with("and 3 more"), "{}", d.alerts[0].body);
    }

    #[test]
    fn nothing_new_says_nothing_and_new_agent_alerts_can_be_turned_off() {
        assert_eq!(decide(&news(false, &[]), None, &Settings::default()), Decision::default());
        let off = Settings { notify_new_agents: false, ..Settings::default() };
        let d = decide(&news(false, &["x"]), None, &off);
        assert!(d.alerts.is_empty());
        assert!(d.summary.is_some(), "the window still says so");
    }

    #[test]
    fn failures_and_blind_spots_alert_only_when_turned_on() {
        let mut failed = news(false, &[]);
        failed.succeeded = false;
        failed.error = Some("AccessDenied".into());
        assert!(decide(&failed, None, &Settings::default()).alerts.is_empty());
        let on = Settings { notify_failing_scans: true, notify_blind_spots: true, ..Settings::default() };
        let d = decide(&failed, None, &on);
        assert_eq!(d.alerts[0].title, "Deckard couldn't scan aws-prod");
        assert_eq!(Click::parse(&d.alerts[0].tag), Some(Click::Source { source_id: "s1".into() }));

        let mut blind = news(false, &[]);
        blind.denied_scopes = 2;
        assert!(decide(&blind, None, &Settings::default()).alerts.is_empty());
        assert_eq!(decide(&blind, None, &on).alerts[0].body, "2 scopes refused");
    }

    #[test]
    fn this_computer_is_called_this_computer() {
        let mut n = news(false, &["Codex CLI"]);
        n.source_id = pipeline::source_id();
        n.source_name = "this-machine".into();
        let d = decide(&n, None, &Settings::default());
        assert_eq!(d.alerts[0].title, "New AI agent on this computer");
        let local = LocalScanRecord {
            started_at: chrono::Utc::now(),
            finished_at: chrono::Utc::now(),
            state: "degraded".into(),
            rows: Some(1),
            blind_spots: vec![("containers".into(), "timeout:6".into())],
            error: None,
        };
        let on = Settings { notify_blind_spots: true, ..Settings::default() };
        let d = decide(&news_local(), Some(&local), &on);
        assert_eq!(d.alerts[0].body, "couldn't look at containers");
    }

    /// `(name, unauthenticated)`, in the store's order: unauthenticated first.
    fn with_mcp(mut n: ScanNews, servers: &[(&str, bool)]) -> ScanNews {
        n.new_mcp_servers = servers
            .iter()
            .map(|&(name, open)| NewMcpServer { external_id: format!("mcp-{name}"), name: name.into(), unauthenticated: open })
            .collect();
        n
    }

    #[test]
    fn a_new_mcp_server_gets_its_own_notification_that_opens_it() {
        let d = decide(&with_mcp(news(false, &["triage"]), &[("github", false)]), None, &Settings::default());
        assert_eq!(d.alerts.len(), 2, "one for agents, one for MCP servers");
        let m = &d.alerts[1];
        assert_eq!(m.title, "New MCP server in aws-prod");
        assert_eq!(m.body, "github");
        assert_eq!(
            Click::parse(&m.tag),
            Some(Click::McpServer { source_id: "s1".into(), external_id: "mcp-github".into() })
        );
        assert_eq!(
            d.summary.as_deref(),
            Some("New AI agent in aws-prod: triage; New MCP server in aws-prod: github")
        );
    }

    #[test]
    fn unauthenticated_mcp_servers_lead_the_notification() {
        let mut n = with_mcp(news(false, &[]), &[("scratch-tools", true)]);
        n.source_id = pipeline::source_id();
        let d = decide(&n, None, &Settings::default());
        assert_eq!(d.alerts.len(), 1);
        assert_eq!(d.alerts[0].title, "New MCP server with no authentication on this computer");
        assert_eq!(d.alerts[0].body, "scratch-tools. Anyone who can reach it can use it.");

        let d = decide(&with_mcp(news(false, &[]), &[("a", true), ("b", true), ("c", false)]), None, &Settings::default());
        assert_eq!(d.alerts[0].title, "2 new MCP servers with no authentication in aws-prod");
        assert_eq!(d.alerts[0].body, "a, b, c. Anyone who can reach them can use them.");
        assert_eq!(
            Click::parse(&d.alerts[0].tag),
            Some(Click::McpServer { source_id: "s1".into(), external_id: "mcp-a".into() })
        );
        let d = decide(&with_mcp(news(false, &[]), &[("x", false), ("y", false)]), None, &Settings::default());
        assert_eq!(d.alerts[0].title, "2 new MCP servers in aws-prod");
    }

    #[test]
    fn mcp_alerts_skip_the_baseline_and_can_be_turned_off() {
        let d = decide(&with_mcp(news(true, &[]), &[("open", true)]), None, &Settings::default());
        assert!(d.alerts.is_empty());
        let off = Settings { notify_new_mcp_servers: false, ..Settings::default() };
        let d = decide(&with_mcp(news(false, &[]), &[("open", true)]), None, &off);
        assert!(d.alerts.is_empty());
        assert_eq!(d.summary.as_deref(), Some("New MCP server with no authentication in aws-prod: open"));
    }

    fn news_local() -> ScanNews {
        let mut n = news(false, &[]);
        n.source_id = pipeline::source_id();
        n
    }
}
