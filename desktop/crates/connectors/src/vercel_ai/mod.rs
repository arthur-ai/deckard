//! Vercel's side of a scan. Port of `discovery/cloud/vercel_ai/connector.py`, whose
//! module docstring is the spec.
//!
//! Lists one team's projects and emits one record per project that looks like it runs an
//! AI agent, by a heuristic, because Vercel has no agent resource: an LLM provider's key
//! among its (or a team-shared) environment variable NAMES, an AI integration with access
//! to it, Agent Runs, AI Gateway or LLM API traffic in Observability Plus, and (opt-in)
//! an AI library in its production deployment's package.json. Every call is made before
//! the first batch; a call that fails part-way still publishes what was found, then
//! fails the scan with Vercel's status. One project's unreadable variables (403, 404,
//! 5xx) skip that project; none of the extra signals can fail a scan.
//!
//! DIFFERENCES. None in what is sent or called. The job-log lines are ported, as log
//! lines.

pub mod client;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeZone, Utc};
use serde_json::{Value, json};

use deckard_core::{
    Sink,
    config::Scan,
    scan::{self as run, Publisher, Record, ScanError},
    time::pydantic_datetime,
};

use client::{
    AGENT_RUNS_PATH, Client, Fail, INTEGRATIONS_PATH, IntegrationConfiguration, MetricAnswer, OBSERVABILITY_QUERY_PATH, Project,
    SHARED_ENV_PATH, Settings,
};

pub const VENDOR: &str = "vercel_ai";
const TEAM_ID_FIELD: &str = "team_id";
const ACCESS_TOKEN_FIELD: &str = "access_token";
const INCLUDE_PROJECTS_FIELD: &str = "include_projects";
const READ_DEPLOYMENT_SOURCES_FIELD: &str = "read_deployment_sources";
pub const SENSITIVE_FIELDS: &[&str] = &[ACCESS_TOKEN_FIELD];
const GLOBAL_SCOPE: &str = "global";

const LLM_PROVIDER_ENV_KEYS: &[&str] = &[
    "AI_GATEWAY_API_KEY",
    "OPENAI_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
    "GEMINI_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "COHERE_API_KEY",
    "DEEPSEEK_API_KEY",
    "PERPLEXITY_API_KEY",
    "TOGETHER_AI_API_KEY",
    "FIREWORKS_API_KEY",
    "CEREBRAS_API_KEY",
    "DEEPINFRA_API_KEY",
    "OPENROUTER_API_KEY",
    "REPLICATE_API_TOKEN",
    "FAL_KEY",
    "HF_TOKEN",
];
const AI_INTEGRATION_TAGS: &[&str] = &["tag_ai", "tag_agents"];
const AI_INTEGRATION_SLUGS: &[&str] =
    &["openai", "xai", "groq", "fal", "deepinfra", "together-ai", "elevenlabs", "perplexity", "replicate"];
const AI_PACKAGE_NAMES: &[&str] = &["ai", "openai", "langchain", "eve"];
const AI_PACKAGE_PREFIXES: &[&str] = &["@ai-sdk/", "@anthropic-ai/", "@mastra/", "@aws-sdk/client-bedrock"];
const AI_GATEWAY_METRIC: &str = "vercel.ai_gateway_request.count";
const AI_GATEWAY_GROUP_BY: &[&str] = &["project_name", "ai_model", "auth_method"];
const EXTERNAL_API_METRIC: &str = "vercel.external_api_request.count";
const EXTERNAL_API_GROUP_BY: &[&str] = &["project_name", "request_hostname"];
const LLM_API_HOSTS: &[&str] = &[
    "api.openai.com",
    "api.anthropic.com",
    "ai-gateway.vercel.sh",
    "generativelanguage.googleapis.com",
    "aiplatform.googleapis.com",
    "api.groq.com",
    "api.mistral.ai",
];
const LLM_API_HOST_PATTERNS: &[(&str, &str)] =
    &[("bedrock-runtime.", ".amazonaws.com"), ("", "-aiplatform.googleapis.com"), ("", ".openai.azure.com")];
const ACTIVITY_WINDOW_MAX_HOURS: i64 = 30 * 24;
const MAX_PROJECT_PAGES: usize = 100;
const BATCH_SIZE: usize = 100;
const SIGNALS: &[&str] = &["environment variable", "shared variable", "AI integration", "Agent Runs", "AI Gateway", "LLM API host", "package"];

/// Every signal that fired for one project. Names only, never values.
#[derive(Default)]
struct Evidence {
    env_keys: Vec<(String, Vec<String>)>,
    shared_env_keys: Vec<(String, Vec<String>)>,
    integrations: BTreeSet<String>,
    packages: BTreeSet<String>,
    package_path: String,
    agent_runs: bool,
    agent_run_count: Option<i64>,
    gateway_models: BTreeSet<String>,
    gateway_auth_methods: BTreeSet<String>,
    gateway_requests: bool,
    llm_hosts: BTreeSet<String>,
}

impl Evidence {
    fn signals(&self) -> Vec<&'static str> {
        let on = [
            !self.env_keys.is_empty(),
            !self.shared_env_keys.is_empty(),
            !self.integrations.is_empty(),
            self.agent_runs,
            self.gateway_requests,
            !self.llm_hosts.is_empty(),
            !self.packages.is_empty(),
        ];
        SIGNALS.iter().zip(on).filter(|(_, on)| *on).map(|(s, _)| *s).collect()
    }

    fn describe(&self) -> String {
        let keys = |keys: &[(String, Vec<String>)]| {
            keys.iter()
                .map(|(k, t)| format!("{k} ({})", if t.is_empty() { "no target".to_string() } else { t.join(", ") }))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let join = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>().join(", ");
        let mut parts = Vec::new();
        if !self.env_keys.is_empty() {
            parts.push(format!("environment variable(s) {}", keys(&self.env_keys)));
        }
        if !self.shared_env_keys.is_empty() {
            parts.push(format!("shared variable(s) {}", keys(&self.shared_env_keys)));
        }
        if !self.integrations.is_empty() {
            parts.push(format!("AI integration(s) {}", join(&self.integrations)));
        }
        if self.agent_runs {
            let count = self.agent_run_count.map_or("production runs".to_string(), |c| format!("{c} production run(s)"));
            parts.push(format!("Agent Runs ({count})"));
        }
        if self.gateway_requests {
            let mut detail = Vec::new();
            if !self.gateway_models.is_empty() {
                detail.push(format!("models {}", join(&self.gateway_models)));
            }
            if !self.gateway_auth_methods.is_empty() {
                detail.push(format!("auth {}", join(&self.gateway_auth_methods)));
            }
            parts.push(format!("AI Gateway requests{}", if detail.is_empty() { String::new() } else { format!(" ({})", detail.join("; ")) }));
        }
        if !self.llm_hosts.is_empty() {
            parts.push(format!("LLM API host(s) {}", join(&self.llm_hosts)));
        }
        if !self.packages.is_empty() {
            parts.push(format!("package(s) {} in {}", join(&self.packages), self.package_path));
        }
        parts.join("; ")
    }
}

/// How much of the team one scan read, for the completeness report.
struct Tally {
    listed: usize,
    pages: usize,
    unaddressable: usize,
    page_cap_hit: bool,
    repeated_cursor: bool,
    filtered_out: usize,
    in_scope: usize,
    scanned: usize,
    flagged: usize,
    by_signal: BTreeMap<&'static str, usize>,
    skipped_undated: usize,
    unreadable: usize,
    unreadable_skipped: usize,
    failed: bool,
    listing_complete: bool,
    stopped: bool,
    missing_names: Vec<String>,
    integrations: String,
    shared_env: String,
    agent_runs: String,
    observability: String,
    sources_read: usize,
    sources_no_tree: usize,
    sources_no_manifest: usize,
    sources_no_deployment: usize,
    sources_denied: usize,
    sources_failed: usize,
}

impl Default for Tally {
    fn default() -> Self {
        let not_read = || "not read".to_string();
        Tally {
            listed: 0,
            pages: 0,
            unaddressable: 0,
            page_cap_hit: false,
            repeated_cursor: false,
            filtered_out: 0,
            in_scope: 0,
            scanned: 0,
            flagged: 0,
            by_signal: BTreeMap::new(),
            skipped_undated: 0,
            unreadable: 0,
            unreadable_skipped: 0,
            failed: false,
            listing_complete: false,
            stopped: false,
            missing_names: Vec::new(),
            integrations: not_read(),
            shared_env: not_read(),
            agent_runs: not_read(),
            observability: not_read(),
            sources_read: 0,
            sources_no_tree: 0,
            sources_no_manifest: 0,
            sources_no_deployment: 0,
            sources_denied: 0,
            sources_failed: 0,
        }
    }
}

/// Run one (source, config) of vendor `vercel_ai` to its outcome. Blocking.
pub fn run_scan(scan: &Scan, sink: &mut dyn Sink, emit_scan_outcomes: bool, should_stop: Option<deckard_core::registry::StopCheck<'_>>) -> Value {
    let mut publisher = run::start(scan, sink);
    if let Some(stop) = should_stop {
        publisher.stop_when(stop);
    }
    let result = self::scan(&mut publisher);
    run::finish(publisher, result, emit_scan_outcomes)
}

impl From<Fail> for ScanError {
    fn from(f: Fail) -> Self {
        match f {
            Fail::Vercel { message, status, code } => {
                ScanError::Vendor { kind: "VercelError", message, status, code: Some(code).filter(|c| !c.is_empty()) }
            }
            Fail::Network { kind, message } => ScanError::other(kind, message),
            Fail::Configuration(m) => ScanError::Configuration(m),
            Fail::Stopped => ScanError::Cancelled,
        }
    }
}

/// `parse_group_names`.
fn group_names(value: Option<&String>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for part in value.map(String::as_str).unwrap_or_default().split(',') {
        let name = part.trim();
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// `VercelConnector.scan`.
fn scan(publisher: &mut Publisher<'_>) -> Result<(), ScanError> {
    let scan = publisher.scan().clone();
    let settings = settings_from(&scan.credentials, &scan.source_fields)?;
    let include = group_names(scan.source_fields.get(INCLUDE_PROJECTS_FIELD));
    log::info!(
        "Vercel scan starting against team {}, {}; deployment sources {}",
        settings.team_id,
        if include.is_empty() { "all projects".to_string() } else { format!("limited to {} project(s) by {INCLUDE_PROJECTS_FIELD}", include.len()) },
        if settings.read_deployment_sources { "read" } else { "not read" }
    );
    let mut tally = Tally::default();
    let mut records: Vec<Record> = Vec::new();
    let result = {
        let mut stop = || publisher.should_stop();
        let mut client = Client::new(&settings, &mut stop);
        collect(&mut client, &settings, &include, scan.lookback_hours, &mut tally, &mut records)
    };
    match result {
        Ok(()) => {}
        Err(Fail::Stopped) => tally.stopped = true,
        Err(e) => {
            if !records.is_empty() {
                tally.failed = true;
                report(&tally, records.len(), &settings);
                for chunk in records.chunks(BATCH_SIZE) {
                    publisher.publish(chunk.to_vec())?;
                }
            }
            return Err(e.into());
        }
    }
    report(&tally, records.len(), &settings);
    for chunk in records.chunks(BATCH_SIZE) {
        publisher.publish(chunk.to_vec())?;
    }
    Ok(())
}

fn collect(
    client: &mut Client<'_>,
    settings: &Settings,
    include: &[String],
    lookback_hours: i64,
    tally: &mut Tally,
    records: &mut Vec<Record>,
) -> Result<(), Fail> {
    let projects = list_projects(client, tally)?;
    let in_scope = in_scope(projects, include, tally);
    tally.in_scope = in_scope.len();
    if in_scope.is_empty() {
        return Ok(());
    }
    let mut evidence: BTreeMap<String, Evidence> = in_scope.iter().map(|p| (p.id.clone(), Evidence::default())).collect();
    let resolver = Resolver::new(&in_scope);

    integrations(client, &in_scope, &mut evidence, tally)?;
    shared_env(client, &mut evidence, tally)?;
    let window = activity_window(lookback_hours, client.now());
    agent_runs(client, settings, window, &resolver, &mut evidence, tally)?;
    observability(client, window, &resolver, &mut evidence, tally)?;

    for project in &in_scope {
        let found = evidence.get_mut(&project.id).expect("one per project");
        client.checkpoint()?;
        let env_read = project_env(client, project, found, tally)?;
        if settings.read_deployment_sources {
            deployment_packages(client, project, found, tally)?;
        }
        if env_read {
            tally.scanned += 1;
        }
        let signals = found.signals();
        if signals.is_empty() {
            if !env_read {
                tally.unreadable_skipped += 1;
            }
            continue;
        }
        tally.flagged += 1;
        for signal in signals {
            *tally.by_signal.entry(signal).or_default() += 1;
        }
        match record_for(project, settings, &found.gateway_models) {
            None => tally.skipped_undated += 1,
            Some(record) => {
                records.push(record);
                log::info!("Vercel project {} flagged by: {}", project.id, found.describe());
            }
        }
    }
    Ok(())
}

fn list_projects(client: &mut Client<'_>, tally: &mut Tally) -> Result<Vec<Project>, Fail> {
    let mut projects: Vec<Project> = Vec::new();
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    loop {
        if tally.pages >= MAX_PROJECT_PAGES {
            tally.page_cap_hit = true;
            return Ok(projects);
        }
        client.checkpoint()?;
        let page = client.projects_page(cursor.as_ref())?;
        tally.pages += 1;
        tally.unaddressable += page.unaddressable;
        for project in page.projects {
            if !projects.iter().any(|p| p.id == project.id) {
                projects.push(project);
            }
        }
        tally.listed = projects.len();
        let Some(next) = page.next else {
            tally.listing_complete = true;
            return Ok(projects);
        };
        if !seen.insert(next.clone()) {
            tally.repeated_cursor = true;
            return Ok(projects);
        }
        cursor = Some(next);
    }
}

fn in_scope(projects: Vec<Project>, include: &[String], tally: &mut Tally) -> Vec<Project> {
    if include.is_empty() {
        return projects;
    }
    let total = projects.len();
    let kept: Vec<Project> = projects.into_iter().filter(|p| include.contains(&p.name) || include.contains(&p.id)).collect();
    tally.filtered_out = total - kept.len();
    tally.missing_names =
        include.iter().filter(|n| !kept.iter().any(|p| &p.name == *n || &p.id == *n)).cloned().collect();
    kept
}

/// `_resolver`: how Agent Runs or a metric names a project, to an in-scope project's id.
struct Resolver {
    ids: BTreeSet<String>,
    by_name: BTreeMap<String, String>,
}

impl Resolver {
    fn new(projects: &[Project]) -> Self {
        Resolver {
            ids: projects.iter().map(|p| p.id.clone()).collect(),
            // A later project of the same name wins, as in the dict comprehension.
            by_name: projects.iter().map(|p| (p.name.clone(), p.id.clone())).collect(),
        }
    }

    fn resolve(&self, project_id: Option<&str>, name: Option<&str>) -> Option<String> {
        if let Some(id) = project_id.filter(|id| self.ids.contains(*id)) {
            return Some(id.to_string());
        }
        let name = name?;
        if let Some(id) = self.by_name.get(name) {
            return Some(id.clone());
        }
        self.ids.contains(name).then(|| name.to_string())
    }
}

fn is_ai_integration(c: &IntegrationConfiguration) -> bool {
    c.active && (c.tag_ids.iter().any(|t| AI_INTEGRATION_TAGS.contains(&t.as_str())) || AI_INTEGRATION_SLUGS.contains(&c.slug.as_str()))
}

fn is_ai_package(name: &str) -> bool {
    AI_PACKAGE_NAMES.contains(&name) || AI_PACKAGE_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn is_llm_host(host: &str) -> bool {
    LLM_API_HOSTS.contains(&host)
        || LLM_API_HOST_PATTERNS.iter().any(|(prefix, suffix)| host.starts_with(prefix) && host.ends_with(suffix) && host.len() > suffix.len())
}

/// `llm_host_filter`.
fn llm_host_filter() -> String {
    let mut hosts: Vec<&str> = LLM_API_HOSTS.to_vec();
    hosts.sort();
    let mut clauses: Vec<String> = hosts.iter().map(|h| format!("request_hostname eq '{h}'")).collect();
    for (prefix, suffix) in LLM_API_HOST_PATTERNS {
        let ends = format!("endswith(request_hostname, '{suffix}')");
        clauses.push(if prefix.is_empty() { ends } else { format!("(startswith(request_hostname, '{prefix}') and {ends})") });
    }
    clauses.join(" or ")
}

/// `activity_window`: (from, to) in epoch seconds.
fn activity_window(lookback_hours: i64, now: f64) -> (i64, i64) {
    let hours = if 0 < lookback_hours && lookback_hours <= ACTIVITY_WINDOW_MAX_HOURS { lookback_hours } else { ACTIVITY_WINDOW_MAX_HOURS };
    let end = now.trunc() as i64;
    (end - hours * 3600, end)
}

/// `granularity_for`.
fn granularity_for(seconds: i64) -> (&'static str, i64) {
    let hours = seconds as f64 / 3600.0;
    if hours <= 1.0 {
        ("minutes", 1)
    } else if hours <= 2.0 {
        ("minutes", 5)
    } else if hours <= 12.0 {
        ("minutes", 15)
    } else if hours <= 72.0 {
        ("hours", 1)
    } else if hours <= 30.0 * 24.0 {
        ("hours", 4)
    } else {
        ("days", 1)
    }
}

/// `_iso`: UTC with milliseconds and `Z`.
fn iso(epoch_seconds: i64) -> String {
    Utc.timestamp_opt(epoch_seconds, 0).single().map(|t| t.format("%Y-%m-%dT%H:%M:%S.000Z").to_string()).unwrap_or_default()
}

fn integrations(client: &mut Client<'_>, in_scope: &[Project], evidence: &mut BTreeMap<String, Evidence>, tally: &mut Tally) -> Result<(), Fail> {
    client.checkpoint()?;
    let Some(configurations) = client.integration_configurations()? else {
        tally.integrations = "refused (403)".into();
        log::warn!(
            "Vercel refused GET {INTEGRATIONS_PATH} to this token (403), so attached AI integrations were not checked; \
             projects are judged by the other signals."
        );
        return Ok(());
    };
    tally.integrations = "read".into();
    let ai: Vec<&IntegrationConfiguration> = configurations.iter().filter(|c| is_ai_integration(c)).collect();
    for project in in_scope {
        for c in &ai {
            if c.covers(&project.id) {
                let name = if !c.slug.is_empty() {
                    c.slug.clone()
                } else {
                    c.integration_id.clone().filter(|i| !i.is_empty()).unwrap_or_else(|| "?".into())
                };
                evidence.get_mut(&project.id).unwrap().integrations.insert(name);
            }
        }
    }
    Ok(())
}

fn shared_env(client: &mut Client<'_>, evidence: &mut BTreeMap<String, Evidence>, tally: &mut Tally) -> Result<(), Fail> {
    client.checkpoint()?;
    let shared = match client.shared_env() {
        Ok(s) => s,
        Err(e) if e.is_call_failure() => {
            tally.shared_env = format!("not read ({})", e.short());
            log::warn!(
                "Vercel GET {SHARED_ENV_PATH} (team-shared environment variables) answered {}, so shared variables were \
                 not checked; the scan goes on without them.",
                e.short()
            );
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    tally.shared_env = format!("read ({} variable(s))", shared.names.len());
    if shared.more_pages {
        log::warn!("Vercel has more team-shared environment variables than one answer carried; only the first page was checked.");
    }
    for name in &shared.names {
        if !LLM_PROVIDER_ENV_KEYS.contains(&name.key.as_str()) {
            continue;
        }
        for project_id in &name.project_ids {
            if let Some(found) = evidence.get_mut(project_id) {
                found.shared_env_keys.push((name.key.clone(), name.targets.clone()));
            }
        }
    }
    Ok(())
}

fn agent_runs(
    client: &mut Client<'_>,
    settings: &Settings,
    window: (i64, i64),
    resolver: &Resolver,
    evidence: &mut BTreeMap<String, Evidence>,
    tally: &mut Tally,
) -> Result<(), Fail> {
    client.checkpoint()?;
    let team = match client.team_slug() {
        Ok(slug) => slug,
        Err(e) if e.is_call_failure() => {
            log::info!("Vercel GET /v2/teams/{{teamId}} answered {}, so Agent Runs is asked by team ID rather than slug.", e.short());
            settings.team_id.clone()
        }
        Err(e) => return Err(e),
    };
    client.checkpoint()?;
    let listed = match client.agent_runs_projects(&team, window) {
        Ok(l) => l,
        Err(e) if e.is_call_failure() => {
            tally.agent_runs = format!("not read ({})", e.short());
            log::warn!(
                "Vercel Agent Runs (GET https://vercel.com{AGENT_RUNS_PATH}, an undocumented endpoint that may change) \
                 answered {}, so Agent Runs was not checked; the scan goes on without it.",
                e.short()
            );
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let (mut matched, mut unmatched) = (0, 0);
    for entry in listed {
        if entry.runs.is_some_and(|r| r <= 0) {
            continue;
        }
        let Some(id) = resolver.resolve(entry.project_id.as_deref(), entry.project_name.as_deref()) else {
            unmatched += 1;
            continue;
        };
        matched += 1;
        let found = evidence.get_mut(&id).unwrap();
        found.agent_runs = true;
        if let Some(runs) = entry.runs {
            found.agent_run_count = Some(found.agent_run_count.unwrap_or(0) + runs);
        }
    }
    tally.agent_runs = format!("read ({matched} project(s) with production runs)");
    if unmatched > 0 {
        log::info!("Vercel Agent Runs named {unmatched} project(s) outside this scan's projects; they are not reported.");
    }
    Ok(())
}

/// `_observability_off`.
fn observability_off(e: &Fail, tally: &mut Tally) -> bool {
    match e.status() {
        Some(402) => {
            tally.observability = "off for this team (402)".into();
            log::info!(
                "Observability Plus not enabled: Vercel POST {OBSERVABILITY_QUERY_PATH} answered 402 for this team, so AI \
                 Gateway and LLM API traffic were not checked."
            );
            true
        }
        Some(403) => {
            tally.observability = "refused (403)".into();
            log::warn!("Vercel refused POST {OBSERVABILITY_QUERY_PATH} to this token (403), so AI Gateway and LLM API traffic were not checked.");
            true
        }
        _ => false,
    }
}

fn observability(
    client: &mut Client<'_>,
    window: (i64, i64),
    resolver: &Resolver,
    evidence: &mut BTreeMap<String, Evidence>,
    tally: &mut Tally,
) -> Result<(), Fail> {
    let (start, end) = (iso(window.0), iso(window.1));
    let granularity = granularity_for(window.1 - window.0);
    let ask = |client: &mut Client<'_>, metric: &str, group_by: &[&str], filter: Option<&str>| -> Result<MetricAnswer, Fail> {
        client.checkpoint()?;
        client.observability_query(metric, group_by, (&start, &end), granularity, filter)
    };
    let mut failures: Vec<(&str, Fail)> = Vec::new();
    match ask(client, AI_GATEWAY_METRIC, AI_GATEWAY_GROUP_BY, None) {
        Ok(answer) => apply_gateway(&answer, resolver, evidence),
        Err(e) if e.is_call_failure() => {
            if observability_off(&e, tally) {
                return Ok(());
            }
            failures.push((AI_GATEWAY_METRIC, e));
        }
        Err(e) => return Err(e),
    }
    // `_ask_llm_hosts`: filtered by Vercel, and unfiltered if it refuses the filter.
    let filter = llm_host_filter();
    let hosts = match ask(client, EXTERNAL_API_METRIC, EXTERNAL_API_GROUP_BY, Some(&filter)) {
        Err(Fail::Vercel { status: Some(400), .. }) => {
            log::warn!(
                "Vercel refused the LLM host filter on {EXTERNAL_API_METRIC} (HTTP 400); asking again without it and \
                 matching the hosts here."
            );
            ask(client, EXTERNAL_API_METRIC, EXTERNAL_API_GROUP_BY, None)
        }
        other => other,
    };
    match hosts {
        Ok(answer) => apply_hosts(&answer, resolver, evidence),
        Err(e) if e.is_call_failure() => {
            if observability_off(&e, tally) {
                return Ok(());
            }
            failures.push((EXTERNAL_API_METRIC, e));
        }
        Err(e) => return Err(e),
    }
    for (metric, failure) in &failures {
        log::warn!(
            "Vercel POST {OBSERVABILITY_QUERY_PATH} for {metric} answered {}; that signal was not checked and the scan \
             goes on without it.",
            failure.short()
        );
    }
    tally.observability = match failures.len() {
        0 => "read".into(),
        1 => format!("partly read ({})", failures[0].1.short()),
        _ => format!("not read ({})", failures[0].1.short()),
    };
    Ok(())
}

fn apply_gateway(answer: &MetricAnswer, resolver: &Resolver, evidence: &mut BTreeMap<String, Evidence>) {
    for group in &answer.groups {
        if group.count.is_some_and(|c| c <= 0.0) {
            continue;
        }
        let Some(id) = resolver.resolve(None, group.get("project_name")) else { continue };
        let found = evidence.get_mut(&id).unwrap();
        found.gateway_requests = true;
        let model = group.get("ai_model").unwrap_or_default().trim();
        if !model.is_empty() {
            found.gateway_models.insert(model.to_string());
        }
        let auth = group.get("auth_method").unwrap_or_default().trim();
        if !auth.is_empty() {
            found.gateway_auth_methods.insert(auth.to_string());
        }
    }
    if answer.at_limit {
        log::warn!(
            "Vercel answered {AI_GATEWAY_METRIC} with as many groups as were asked for; projects past that were not \
             checked for AI Gateway requests."
        );
    }
}

fn apply_hosts(answer: &MetricAnswer, resolver: &Resolver, evidence: &mut BTreeMap<String, Evidence>) {
    for group in &answer.groups {
        if group.count.is_some_and(|c| c <= 0.0) {
            continue;
        }
        let host = group.get("request_hostname").unwrap_or_default().trim().to_lowercase();
        if !is_llm_host(&host) {
            continue;
        }
        if let Some(id) = resolver.resolve(None, group.get("project_name")) {
            evidence.get_mut(&id).unwrap().llm_hosts.insert(host);
        }
    }
    if answer.at_limit {
        log::warn!(
            "Vercel answered {EXTERNAL_API_METRIC} with as many groups as were asked for; projects past that were not \
             checked for LLM API requests."
        );
    }
}

/// `env_failure_is_partial`.
fn env_failure_is_partial(status: Option<u16>) -> bool {
    status.is_some_and(|s| s == 403 || s == 404 || s >= 500)
}

fn project_env(client: &mut Client<'_>, project: &Project, found: &mut Evidence, tally: &mut Tally) -> Result<bool, Fail> {
    let env = match client.project_env(&project.id) {
        Ok(env) => env,
        Err(e @ Fail::Vercel { .. }) => {
            if !env_failure_is_partial(e.status()) {
                return Err(e);
            }
            tally.unreadable += 1;
            let status = e.status().unwrap_or_default();
            log::warn!(
                "Vercel project {}: its environment variables answered HTTP {status}, so they were not checked{}{}.",
                project.id,
                if found.signals().is_empty() { " and it is skipped" } else { "" },
                match status {
                    403 => " (its user needs a team role that can view this project)",
                    404 => " (probably deleted during the scan)",
                    _ => "",
                }
            );
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    if env.hidden_production_count > 0 {
        log::warn!(
            "Vercel project {} has {} production environment variable(s) this token cannot see, so an LLM provider key \
             among them would be missed. A token whose user can view production variables sees them.",
            project.id,
            env.hidden_production_count
        );
    }
    if env.more_pages {
        log::warn!("Vercel project {} has more environment variables than one answer carried; only the first page was checked.", project.id);
    }
    found.env_keys.extend(
        env.names.into_iter().filter(|n| LLM_PROVIDER_ENV_KEYS.contains(&n.key.as_str())).map(|n| (n.key, n.targets)),
    );
    Ok(true)
}

fn deployment_packages(client: &mut Client<'_>, project: &Project, found: &mut Evidence, tally: &mut Tally) -> Result<(), Fail> {
    let Some(deployment) = &project.production_deployment else {
        tally.sources_no_deployment += 1;
        return Ok(());
    };
    if deployment.from_git {
        tally.sources_no_tree += 1;
        return Ok(());
    }
    client.checkpoint()?;
    let manifest = match client.deployment_package_json(&deployment.id) {
        Ok(m) => m,
        Err(e @ Fail::Vercel { .. }) => {
            match e.status() {
                Some(404) => tally.sources_no_tree += 1,
                Some(403) => tally.sources_denied += 1,
                _ => {
                    tally.sources_failed += 1;
                    log::warn!("Vercel project {}: its production deployment's package.json was not read ({}).", project.id, e.short());
                }
            }
            return Ok(());
        }
        Err(e @ Fail::Network { .. }) => {
            tally.sources_failed += 1;
            log::warn!("Vercel project {}: its production deployment's package.json was not read ({}).", project.id, e.short());
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let Some(manifest) = manifest else {
        tally.sources_no_manifest += 1;
        return Ok(());
    };
    tally.sources_read += 1;
    let packages: BTreeSet<String> = manifest.dependency_names.into_iter().filter(|n| is_ai_package(n)).collect();
    if !packages.is_empty() {
        found.packages.extend(packages);
        found.package_path = manifest.path;
    }
    Ok(())
}

/// `record_for`: None when Vercel gave no time to date it by.
fn record_for(project: &Project, settings: &Settings, models: &BTreeSet<String>) -> Option<Record> {
    let Some(latest) = project.activity_ms.iter().max() else {
        log::warn!(
            "Vercel project {} reported no deployment or update time; skipped, because last_seen is required and \
             inventing one would date the record to the scan",
            project.id
        );
        return None;
    };
    let last_seen: DateTime<Utc> = Utc.timestamp_millis_opt(*latest).single()?;
    let mut record = json!({
        "external_id": project.id,
        "name": project.name,
        "last_seen": pydantic_datetime(last_seen.fixed_offset()),
        "creation_source": {
            "vendor": VENDOR,
            "address": {"instance": settings.team_id, "scope": GLOBAL_SCOPE, "resource_id": project.id},
            "observations": {"occurrences": [], "permissions": [], "service_names": []},
            "type": "CLOUD",
        },
    });
    if !models.is_empty() {
        record["llm_models"] = models.iter().map(|m| json!({"name": m})).collect();
    }
    Some(Record::Agent(record))
}

fn report(tally: &Tally, records: usize, settings: &Settings) {
    let by_signal: Vec<String> =
        SIGNALS.iter().filter_map(|s| tally.by_signal.get(s).filter(|n| **n > 0).map(|n| format!("{n} by {s}"))).collect();
    log::info!(
        "Vercel scan listed {} project(s) over {} page(s); {} outside {INCLUDE_PROJECTS_FIELD}; {} scanned, {} unreadable; {} \
         flagged ({}); {records} record(s), {} skipped",
        tally.listed,
        tally.pages,
        tally.filtered_out,
        tally.scanned,
        tally.unreadable,
        tally.flagged,
        if by_signal.is_empty() { "no signal fired".to_string() } else { by_signal.join(", ") },
        tally.skipped_undated + tally.unreadable_skipped
    );
    let sources = if settings.read_deployment_sources {
        format!(
            "{} package.json read, {} Git or without a file tree, {} without a package.json, {} without a production \
             deployment, {} refused, {} failed",
            tally.sources_read, tally.sources_no_tree, tally.sources_no_manifest, tally.sources_no_deployment, tally.sources_denied, tally.sources_failed
        )
    } else {
        format!("not read ({READ_DEPLOYMENT_SOURCES_FIELD} is off)")
    };
    log::info!(
        "Vercel signals read: integrations {}; shared variables {}; Agent Runs {}; observability {}; deployment sources {sources}",
        tally.integrations,
        tally.shared_env,
        tally.agent_runs,
        tally.observability
    );
    let of = if tally.in_scope > 0 { tally.in_scope } else { tally.listed };
    if tally.sources_denied > 0 {
        log::warn!("Vercel refused {} deployment file tree(s) to this token (403); those projects' package.json were not checked.", tally.sources_denied);
    }
    if tally.failed {
        log::warn!(
            "Vercel scan failed part-way after scanning {} of {of} project(s); the {records} record(s) found before the \
             failure are published, then the scan fails.",
            tally.scanned
        );
    }
    if tally.unreadable > 0 {
        log::warn!(
            "Vercel scan could not read the environment variables of {} project(s), named above; {} with no other signal \
             were skipped, so the answer is partial.",
            tally.unreadable,
            tally.unreadable_skipped
        );
    }
    if tally.stopped {
        log::warn!(
            "Vercel scan stopped early on request after scanning {} of {of} project(s){}; the records found so far are all \
             that is reported.",
            tally.scanned,
            if tally.listing_complete { "" } else { ", before the project list was complete" }
        );
    }
    if tally.page_cap_hit {
        log::warn!(
            "Vercel project list stopped at {} pages ({} projects); projects past that were not read. Limit the source \
             with {INCLUDE_PROJECTS_FIELD}.",
            tally.pages,
            tally.listed
        );
    }
    if tally.repeated_cursor {
        log::warn!(
            "Vercel returned a page cursor it had already returned, so the project list was ended after {} page(s) \
             rather than read in a loop; projects past that point may be missing.",
            tally.pages
        );
    }
    if tally.unaddressable > 0 {
        log::warn!("Vercel returned {} project(s) without an id; skipped, because the id is the record's identity.", tally.unaddressable);
    }
    if !tally.missing_names.is_empty() && tally.listing_complete {
        log::warn!("{INCLUDE_PROJECTS_FIELD} names project(s) not in this team, matched by name or id: {}", tally.missing_names.join(", "));
    }
    if tally.listing_complete && tally.listed == 0 {
        log::warn!("Vercel listed no projects for team_id. If projects are expected, check that the token was created with access to that team.");
    }
}

/// `settings_from`.
fn settings_from(credentials: &BTreeMap<String, String>, fields: &BTreeMap<String, String>) -> Result<Settings, ScanError> {
    let team_id = fields.get(TEAM_ID_FIELD).map(|v| v.trim().to_string()).unwrap_or_default();
    let token = credentials.get(ACCESS_TOKEN_FIELD).map(|v| v.trim().to_string()).unwrap_or_default();
    let missing: Vec<&str> =
        [(TEAM_ID_FIELD, &team_id), (ACCESS_TOKEN_FIELD, &token)].iter().filter(|(_, v)| v.is_empty()).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return Err(ScanError::Configuration(format!(
            "Vercel source is missing required field(s): {}. {TEAM_ID_FIELD} is a source field; {ACCESS_TOKEN_FIELD} is a secret.",
            missing.join(", ")
        )));
    }
    // `str.isprintable` is false for whitespace other than ' ', and for controls.
    let bad = |s: &str| s.chars().any(|c| c.is_whitespace() || c.is_control());
    if bad(&token) {
        return Err(ScanError::Configuration(format!(
            "Vercel source's {ACCESS_TOKEN_FIELD} contains whitespace or control characters. Paste the token alone."
        )));
    }
    if bad(&team_id) {
        return Err(ScanError::Configuration(format!(
            "Vercel source's {TEAM_ID_FIELD} contains whitespace or control characters. Use the team's ID, which starts team_."
        )));
    }
    let raw = fields.get(READ_DEPLOYMENT_SOURCES_FIELD).map(|v| v.trim().to_lowercase()).unwrap_or_default();
    let read_deployment_sources = match raw.as_str() {
        "" | "false" => false,
        "true" => true,
        _ => {
            return Err(ScanError::Configuration(format!(
                "Vercel source's {READ_DEPLOYMENT_SOURCES_FIELD} must be one of: true, false."
            )));
        }
    };
    Ok(Settings { team_id, access_token: token, read_deployment_sources })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_filter_and_window_match_the_engine() {
        assert!(llm_host_filter().starts_with("request_hostname eq 'ai-gateway.vercel.sh' or request_hostname eq 'aiplatform.googleapis.com'"));
        assert!(llm_host_filter().ends_with(
            "(startswith(request_hostname, 'bedrock-runtime.') and endswith(request_hostname, '.amazonaws.com')) or \
             endswith(request_hostname, '-aiplatform.googleapis.com') or endswith(request_hostname, '.openai.azure.com')"
        ));
        assert_eq!(activity_window(0, 1000000.7), (1000000 - 720 * 3600, 1000000));
        assert_eq!(granularity_for(24 * 3600), ("hours", 1));
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert!(is_llm_host("us-central1-aiplatform.googleapis.com"));
        assert!(!is_llm_host("-aiplatform.googleapis.com"));
        assert!(is_ai_package("@ai-sdk/openai") && !is_ai_package("aix"));
    }

    #[test]
    fn settings_are_validated_without_echoing_them() {
        let fields = BTreeMap::from([("team_id".to_string(), "team_x".to_string())]);
        let e = settings_from(&BTreeMap::new(), &fields).err().unwrap();
        assert_eq!(e.to_string(), "DiscoveryConfigurationError: Vercel source is missing required field(s): access_token. team_id is a source field; access_token is a secret.");
        let creds = BTreeMap::from([("access_token".to_string(), "a b".to_string())]);
        assert!(settings_from(&creds, &fields).err().unwrap().to_string().contains("whitespace"));
        let mut fields = fields;
        fields.insert("read_deployment_sources".into(), "yes".into());
        let creds = BTreeMap::from([("access_token".to_string(), "tok".to_string())]);
        assert!(settings_from(&creds, &fields).err().unwrap().to_string().ends_with("must be one of: true, false."));
    }
}
