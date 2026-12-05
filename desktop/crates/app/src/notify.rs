//! What a finished scan tells the user: OS notifications, and a line in the window.
//!
//! - New agents: an agent its source never reported before. One notification per scan
//!   ("3 new AI agents in aws-prod"); clicking it opens the first of them.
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
fn names(news: &ScanNews) -> String {
    const SHOWN: usize = 5;
    let mut out: Vec<String> = news.new_agents.iter().take(SHOWN).map(|a| a.name.clone()).collect();
    if news.new_agents.len() > SHOWN {
        out.push(format!("and {} more", news.new_agents.len() - SHOWN));
    }
    out.join(", ")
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
    } else if !news.new_agents.is_empty() {
        let n = news.new_agents.len();
        let title = if n == 1 {
            format!("New AI agent {}", if is_local { "on this computer".into() } else { format!("in {label}") })
        } else {
            format!("{n} new AI agents {}", if is_local { "on this computer".into() } else { format!("in {label}") })
        };
        d.summary = Some(format!("{title}: {}", names(news)));
        if settings.notify_new_agents {
            let first = &news.new_agents[0];
            d.alerts.push(Alert {
                tag: Click::Agent { source_id: news.source_id.clone(), external_id: first.external_id.clone() }.tag(),
                title,
                body: names(news),
            });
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
    use deckard_store::NewAgent;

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

    fn news_local() -> ScanNews {
        let mut n = news(false, &[]);
        n.source_id = pipeline::source_id();
        n
    }
}
