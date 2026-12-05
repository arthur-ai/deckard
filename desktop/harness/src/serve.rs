//! Serve mode: the fake AWS and the fake Google, alone, on a fixed port, answering from a
//! scenario that can be switched while they run.
//!
//!     deckard-harness serve --scenario aws-new-agent [--state 1] [--port 4599]
//!
//! Point a scan at it: `AWS_ENDPOINT_URL=http://127.0.0.1:4599` (the fake AWS picks its
//! fixtures by the access key that signed the request; any secret is accepted), and
//! `DECKARD_TEST_GOOGLE_ENDPOINT=http://127.0.0.1:4599` for Google. A webhook destination
//! can be `http://127.0.0.1:4599/__events/<name>`; `GET` it to see what arrived.
//!
//! SCENARIOS. `fixtures` and `gcp`: what the differential harness answers. Every folder
//! in `fixtures/serve/` is one more, with a folder per state (`1`, `2`, ...); a state
//! holds `aws/` and `gcp/` fixtures laid out as the harness's, and answers what it has
//! and otherwise what the states before it have. So a state need only hold what changes.
//!
//! SWITCHING. `POST /__scenario` with `{"scenario": "aws-new-agent", "state": "2"}`
//! (`state` defaults to the first); `GET /__scenario` says what is served and what could
//! be.
//!
//! `aws-new-agent`: one AWS account (key `AKIASERVEEXAMPLE0001`, region us-east-1) with
//! one Bedrock agent in state 1 and a second, new one in state 2.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

use anyhow::{Context, Result, bail};
use axum::{Json, extract::State as Extract, http::StatusCode};
use serde_json::{Value, json};

use crate::fake_aws::{Recorded, Roots, State};

pub const DEFAULT_PORT: u16 = 4599;

fn harness_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

/// Every scenario and its states, in order.
fn scenarios() -> Vec<(String, Vec<String>)> {
    let mut all = vec![("fixtures".to_string(), vec!["1".to_string()]), ("gcp".to_string(), vec!["1".to_string()])];
    let serve = harness_root().join("fixtures/serve");
    let mut names: Vec<String> = std::fs::read_dir(&serve)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let mut states: Vec<String> = std::fs::read_dir(serve.join(&name))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        states.sort_by_key(|s| (s.len(), s.clone()));
        all.push((name, states));
    }
    all
}

/// The fixture roots for one state: it, then the states before it.
fn roots(scenario: &str, state: Option<&str>) -> Result<(Roots, String)> {
    let root = harness_root();
    let base = Roots { aws: vec![root.join("fixtures/aws")], gcp: vec![root.join("fixtures/gcp")] };
    if scenario == "fixtures" || scenario == "gcp" {
        return Ok((base, "1".into()));
    }
    let (_, states) = scenarios().into_iter().find(|(n, _)| n == scenario).with_context(|| format!("no scenario {scenario}"))?;
    let state = state.map(str::to_string).or_else(|| states.first().cloned()).context("the scenario has no states")?;
    let upto = states.iter().position(|s| *s == state).with_context(|| format!("{scenario} has no state {state}"))?;
    let dir = root.join("fixtures/serve").join(scenario);
    let mut roots = Roots::default();
    for s in states[..=upto].iter().rev() {
        roots.aws.push(dir.join(s).join("aws"));
        roots.gcp.push(dir.join(s).join("gcp"));
    }
    Ok((roots, state))
}

/// What is served now, shared with the handlers.
fn current_label() -> &'static Mutex<(String, String)> {
    static CURRENT: std::sync::OnceLock<Mutex<(String, String)>> = std::sync::OnceLock::new();
    CURRENT.get_or_init(|| Mutex::new(("fixtures".into(), "1".into())))
}

fn describe() -> Value {
    let (scenario, state) = current_label().lock().unwrap().clone();
    json!({
        "scenario": scenario,
        "state": state,
        "available": scenarios().into_iter().map(|(n, s)| json!({"scenario": n, "states": s})).collect::<Vec<_>>(),
    })
}

pub async fn current() -> Json<Value> {
    Json(describe())
}

pub async fn switch(Extract(state): Extract<State>, Json(body): Json<Value>) -> Result<Json<Value>, (StatusCode, String)> {
    let scenario = body["scenario"].as_str().unwrap_or_default().to_string();
    let wanted = match &body["state"] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let (roots, label) = roots(&scenario, wanted.as_deref()).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    *state.roots.write().unwrap() = roots;
    *current_label().lock().unwrap() = (scenario.clone(), label.clone());
    println!("now serving {scenario} state {label}");
    Ok(Json(describe()))
}

pub async fn main(args: Vec<String>) -> Result<()> {
    let mut scenario = None;
    let mut wanted = None;
    let mut port = DEFAULT_PORT;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--scenario" => scenario = Some(it.next().context("--scenario needs a name")?),
            "--state" => wanted = Some(it.next().context("--state needs a value")?),
            "--port" => port = it.next().context("--port needs a number")?.parse()?,
            other => bail!("unknown argument {other}"),
        }
    }
    let scenario = scenario.context("serve needs --scenario NAME")?;
    let (roots, label) = roots(&scenario, wanted.as_deref())?;
    *current_label().lock().unwrap() = (scenario.clone(), label.clone());
    let state = State { roots: Arc::new(RwLock::new(roots)), recorded: Arc::new(Mutex::new(Recorded::default())) };
    state.recorded.lock().unwrap().phase = "serve".into();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("port {port} is taken"))?;
    let base = format!("http://127.0.0.1:{port}");
    println!("serving {scenario} state {label} on {base}");
    println!("  AWS_ENDPOINT_URL={base}   (access key AKIASERVEEXAMPLE0001 for aws-new-agent; any secret)");
    println!("  DECKARD_TEST_GOOGLE_ENDPOINT={base}");
    println!("  switch: curl -X POST {base}/__scenario -H 'content-type: application/json' -d '{{\"scenario\": \"{scenario}\", \"state\": \"2\"}}'");
    println!("Ctrl-C to stop.");
    axum::serve(listener, crate::router(state)).with_graceful_shutdown(async { let _ = tokio::signal::ctrl_c().await; }).await?;
    Ok(())
}

/// The differential run's check of serve mode: deckard-headless scans `aws-new-agent` in
/// state 1, the scenario is switched over HTTP, and the second scan finds one agent
/// more. True if it failed.
pub async fn check(port_bin: &Path, root: &Path, base: &str, state: &State) -> Result<bool> {
    let out = root.join("out/serve");
    std::fs::create_dir_all(&out)?;
    let config = out.join("discovery.yaml");
    std::fs::write(
        &config,
        "version: 1\nschedule: {interval: 1h}\nsources:\n  - name: dev-account\n    vendor: aws_bedrock\n    fields:\n      \
         - {key: regions, value: us-east-1}\n      - {key: access_key_id, value: AKIASERVEEXAMPLE0001}\n      - {key: \
         secret_access_key, value: anything}\n    configs:\n      - {name: default, query: '', query_language: none, \
         lookback_window_seconds: 3600}\ndestination:\n  type: webhook\n  url: \"${DECKARD_WEBHOOK_URL}\"\n  \
         allow_insecure_http: true\n",
    )?;
    let saved = state.roots.read().unwrap().clone();
    post_scenario(base, &json!({"scenario": "aws-new-agent", "state": 1})).await?;
    let mut counts = Vec::new();
    for (n, phase) in ["serve-1", "serve-2"].iter().enumerate() {
        if n == 1 {
            post_scenario(base, &json!({"scenario": "aws-new-agent", "state": "2"})).await?;
        }
        state.recorded.lock().unwrap().phase = phase.to_string();
        let output = tokio::process::Command::new(port_bin)
            .args(["--once", "--config"])
            .arg(&config)
            .env("AWS_ENDPOINT_URL", base)
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("DECKARD_WEBHOOK_URL", format!("{base}/__events/{phase}"))
            .env_remove("AWS_PROFILE")
            .output()
            .await?;
        std::fs::write(out.join(format!("{phase}.log")), [output.stdout, output.stderr].concat())?;
        let events = state.recorded.lock().unwrap().events.get(*phase).cloned().unwrap_or_default();
        counts.push(events.iter().filter(|e| e["event_type"] == "arthur.discovery.agent").count());
    }
    *state.roots.write().unwrap() = saved;
    let ok = counts == [1, 2];
    println!("agents in state 1 then 2: {counts:?}{}", if ok { "" } else { " (expected [1, 2])" });
    Ok(!ok)
}

/// `POST /__scenario` over plain HTTP, without an HTTP client crate.
async fn post_scenario(base: &str, body: &Value) -> Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = base.trim_start_matches("http://");
    let mut stream = tokio::net::TcpStream::connect(address).await?;
    let body = body.to_string();
    let request = format!(
        "POST /__scenario HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    if !response.starts_with("HTTP/1.1 200") {
        bail!("switching the scenario failed: {response}");
    }
    Ok(response)
}
