//! The differential harness: run the engine image and `deckard-headless` on one config,
//! against one fake AWS and the same local folders, and diff what each sent to its
//! destination.
//!
//!     deckard-harness [--image REF] [--only engine|port] [--port-bin PATH] [--live]
//!
//! SCENARIOS. `fixtures` always: `scenarios/discovery.yaml`, its aws_bedrock sources
//! answered from `fixtures/aws/` and its local sources reading `fixtures/local/`. With
//! `--live`, also `live`: this machine, scanned now by the osquery spike's scanner into a
//! temporary folder outside the repo, read by one local source. The live scan and what
//! both sides sent from it land in `out/live/`, which git ignores; the temporary folder is
//! removed afterwards.
//!
//! Per scenario:
//! 1. Serves the fake AWS (`fake_aws`) and an event receiver on one loopback port.
//! 2. Runs the engine image in Docker on the host network, the scenario's folder mounted
//!    at `/etc/deckard` and each local folder at its own path (so a path in a message
//!    reads the same on both sides), until it has reported one scan outcome per
//!    (source, config); then removes the container.
//! 3. Runs `deckard-headless --once` on the same config.
//! 4. Masks what differs run to run, sorts, and diffs the two event lists, and the two
//!    lists of AWS calls made.
//!
//! Writes everything to `out/<scenario>/` and exits 1 on any difference or any missing
//! fixture.

mod fake_aws;
mod normalize;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use axum::{Json, Router, extract::Path as UrlPath, routing::post};
use fake_aws::{Recorded, State};
use serde_json::Value;

const DEFAULT_IMAGE: &str = "arthurplatform/deckard:0.2.3";
const ENGINE_TIMEOUT: Duration = Duration::from_secs(300);

struct Args {
    image: String,
    only: Option<String>,
    port_bin: PathBuf,
    live: bool,
}

fn args() -> Result<Args> {
    let mut image = DEFAULT_IMAGE.to_string();
    let mut only = None;
    let mut port_bin = std::env::current_exe()?.with_file_name("deckard-headless");
    let mut live = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--image" => image = it.next().context("--image needs a value")?,
            "--only" => only = Some(it.next().context("--only needs engine or port")?),
            "--port-bin" => port_bin = it.next().context("--port-bin needs a path")?.into(),
            "--live" => live = true,
            other => bail!("unknown argument {other}"),
        }
    }
    Ok(Args { image, only, port_bin, live })
}

/// One config both sides run, and what the engine's container needs to read it.
struct Scenario {
    name: &'static str,
    /// The folder holding `discovery.yaml` and any file it names.
    dir: PathBuf,
    /// Local folders, mounted read-only at the same path.
    mounts: Vec<PathBuf>,
    /// Environment both sides get.
    env: Vec<(String, String)>,
}

/// Removes a folder however the harness exits.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = args()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    let desktop = root.parent().context("the harness sits in the workspace")?.to_path_buf();

    let state = State { fixtures: root.join("fixtures/aws"), recorded: Arc::new(Mutex::new(Recorded::default())) };
    let app = Router::new()
        .route("/__events/{phase}", post(receive))
        .fallback(fake_aws::handle)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let base = format!("http://127.0.0.1:{port}");
    println!("fake AWS and receiver on {base}");

    let local = root.join("fixtures/local");
    let mut scenarios = vec![Scenario {
        name: "fixtures",
        dir: root.join("scenarios"),
        mounts: vec![local.clone()],
        env: vec![("HARNESS_LOCAL".into(), local.display().to_string())],
    }];
    let mut _live_scan = None;
    if args.live {
        let (scenario, scan) = live(&desktop, &root.join("out/live"))?;
        scenarios.push(scenario);
        _live_scan = Some(scan);
    }

    let mut failed = false;
    for scenario in &scenarios {
        println!("\n== {} ==", scenario.name);
        failed |= run(&args, scenario, &base, &state, &root.join("out").join(scenario.name)).await?;
    }
    if !state.recorded.lock().unwrap().misses.is_empty() {
        failed = true;
        println!("\nFIXTURE MISSES (a missing fixture would pass as a refused part):");
        for miss in &state.recorded.lock().unwrap().misses {
            println!("  {miss}");
        }
    }
    if failed {
        println!("\nFAILED");
        std::process::exit(1);
    }
    println!("\nall scenarios identical");
    Ok(())
}

/// Scan this machine into a temporary folder and write a config reading it.
fn live(desktop: &Path, out: &Path) -> Result<(Scenario, TempDir)> {
    let spike = desktop.join("spikes/osquery");
    let status = Command::new(spike.join("stage.sh")).stdout(Stdio::null()).status().context("running stage.sh")?;
    if !status.success() {
        bail!("spikes/osquery/stage.sh failed");
    }
    let folder = std::env::temp_dir().join(format!("deckard-harness-live-{}", std::process::id()));
    let scan = TempDir(folder.clone());
    std::fs::create_dir_all(&folder)?;
    let output = Command::new(spike.join("stage/bin/scanner")).arg("--out").arg(&folder).output()?;
    if !output.status.success() {
        bail!("the scanner failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    std::fs::create_dir_all(out)?;
    // The scanner writes files only its user can read; the engine runs as another.
    for entry in std::fs::read_dir(&folder)? {
        let path = entry?.path();
        let mut perms = std::fs::metadata(&path)?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
        std::fs::set_permissions(&path, perms)?;
    }
    let config = format!(
        "# Written by the harness for --live: this machine, scanned now. Not for the repo.\n\
         version: 1\n\
         schedule:\n\
         \x20 interval: 6h\n\
         \x20 max_concurrent_scans: 1\n\
         sources:\n\
         \x20 - name: this-machine\n\
         \x20   vendor: local\n\
         \x20   fields:\n\
         \x20     - {{key: inventory_dir, value: \"{}\"}}\n\
         \x20   configs:\n\
         \x20     - {{name: vendored-catalog, query: \"\", query_language: none, lookback_window_seconds: 86400}}\n\
         destination:\n\
         \x20 type: webhook\n\
         \x20 url: \"${{DECKARD_WEBHOOK_URL}}\"\n\
         \x20 allow_insecure_http: true\n\
         emit_scan_outcomes: true\n",
        folder.display()
    );
    std::fs::write(out.join("discovery.yaml"), config)?;
    Ok((Scenario { name: "live", dir: out.to_path_buf(), mounts: vec![folder], env: Vec::new() }, scan))
}

/// Run one scenario on both sides and diff them. True if it failed.
async fn run(args: &Args, scenario: &Scenario, base: &str, state: &State, out: &Path) -> Result<bool> {
    std::fs::create_dir_all(out)?;
    let config = scenario.dir.join("discovery.yaml");
    let expected = expected_outcomes(&config)?;
    println!("expecting {expected} scan outcome(s) from each side");
    let engine_phase = format!("{}-engine", scenario.name);
    let port_phase = format!("{}-port", scenario.name);

    let run_engine = args.only.as_deref() != Some("port");
    let run_port = args.only.as_deref() != Some("engine");
    if run_engine {
        set_phase(state, &engine_phase);
        let started = Instant::now();
        engine(&args.image, scenario, base, state, &engine_phase, expected, out).await?;
        println!("engine done in {:.1}s", started.elapsed().as_secs_f64());
    }
    if run_port {
        set_phase(state, &port_phase);
        let started = Instant::now();
        port_run(&args.port_bin, scenario, &config, base, &port_phase, out)?;
        println!("port done in {:.1}s", started.elapsed().as_secs_f64());
    }

    let recorded = state.recorded.lock().unwrap();
    let mut failed = false;
    for (side, phase) in [("engine", &engine_phase), ("port", &port_phase)] {
        let events = normalize::events(recorded.events.get(phase).cloned().unwrap_or_default());
        std::fs::write(out.join(format!("{side}.events.json")), normalize::pretty(&events))?;
        let mut calls = recorded.calls.get(phase).cloned().unwrap_or_default();
        calls.sort();
        std::fs::write(out.join(format!("{side}.calls.txt")), calls.join("\n") + "\n")?;
        println!("{side}: {}", normalize::summary(&events));
        if (side == "engine" && run_engine || side == "port" && run_port)
            && normalize::outcomes(&events) != expected
        {
            failed = true;
            println!("{side} sent {} scan outcome(s), not {expected}", normalize::outcomes(&events));
        }
    }
    if run_engine && run_port {
        for (what, a, b) in
            [("events", "engine.events.json", "port.events.json"), ("AWS calls", "engine.calls.txt", "port.calls.txt")]
        {
            let left = std::fs::read_to_string(out.join(a))?;
            let right = std::fs::read_to_string(out.join(b))?;
            let diff = similar::TextDiff::from_lines(&left, &right)
                .unified_diff()
                .context_radius(4)
                .header(&format!("engine {what}"), &format!("port {what}"))
                .to_string();
            let file = out.join(format!("{}.diff", what.replace(' ', "-").to_lowercase()));
            std::fs::write(&file, &diff)?;
            if diff.is_empty() {
                println!("{what}: identical");
            } else {
                failed = true;
                println!("\n{what} DIFFER ({}):\n{diff}", file.display());
            }
        }
    }
    Ok(failed)
}

async fn receive(
    axum::extract::State(state): axum::extract::State<State>,
    UrlPath(phase): UrlPath<String>,
    Json(batch): Json<Vec<Value>>,
) -> Json<Value> {
    state.recorded.lock().unwrap().events.entry(phase).or_default().extend(batch);
    Json(Value::Object(Default::default()))
}

fn set_phase(state: &State, phase: &str) {
    state.recorded.lock().unwrap().phase = phase.to_string();
}

fn outcomes(state: &State, phase: &str) -> usize {
    let recorded = state.recorded.lock().unwrap();
    recorded.events.get(phase).map_or(0, |events| normalize::outcomes(events))
}

/// One outcome per (source, config) pair in the file.
fn expected_outcomes(config: &Path) -> Result<usize> {
    let text = std::fs::read_to_string(config)?;
    let yaml: Value = serde_yaml_ng::from_str(&text)?;
    Ok(yaml["sources"]
        .as_array()
        .context("config has no sources")?
        .iter()
        .map(|s| s["configs"].as_array().map_or(0, Vec::len))
        .sum())
}

/// Removes the engine's container however the harness exits.
struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

async fn engine(
    image: &str,
    scenario: &Scenario,
    base: &str,
    state: &State,
    phase: &str,
    expected: usize,
    out: &Path,
) -> Result<()> {
    let name = format!("deckard-harness-{}-{}", scenario.name, std::process::id());
    let mut command = Command::new("docker");
    command
        .args(["run", "-d", "--name", &name, "--network", "host", "--read-only"])
        .args(["--tmpfs", "/tmp", "--user", "65532:65532"])
        .args(["-e", "ML_ENGINE_DISCOVERY_CONFIG=/etc/deckard/discovery.yaml"])
        .args(["-e", &format!("AWS_ENDPOINT_URL={base}")])
        .args(["-e", &format!("DECKARD_WEBHOOK_URL={base}/__events/{phase}")])
        .args(["-e", "AWS_EC2_METADATA_DISABLED=true"])
        .args(["-v", &format!("{}:/etc/deckard:ro", scenario.dir.display())]);
    for (k, v) in &scenario.env {
        command.args(["-e", &format!("{k}={v}")]);
    }
    for mount in &scenario.mounts {
        command.args(["-v", &format!("{0}:{0}:ro", mount.display())]);
    }
    let status = command.arg(image).stdout(Stdio::null()).status()?;
    if !status.success() {
        bail!("docker run failed");
    }
    let container = Container(name.clone());
    let deadline = Instant::now() + ENGINE_TIMEOUT;
    let result = loop {
        if outcomes(state, phase) >= expected {
            break Ok(());
        }
        if Instant::now() > deadline {
            break Err(anyhow::anyhow!("engine did not report {expected} outcomes in time"));
        }
        let running = Command::new("docker").args(["inspect", "-f", "{{.State.Running}}", &name]).output()?;
        if String::from_utf8_lossy(&running.stdout).trim() != "true" {
            break Err(anyhow::anyhow!("engine container exited early"));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let logs = Command::new("docker").args(["logs", &name]).output()?;
    std::fs::write(out.join("engine.log"), [logs.stdout, logs.stderr].concat())?;
    drop(container);
    result.with_context(|| format!("see {}", out.join("engine.log").display()))
}

fn port_run(bin: &Path, scenario: &Scenario, config: &Path, base: &str, phase: &str, out: &Path) -> Result<()> {
    let output = Command::new(bin)
        .args(["--once", "--config"])
        .arg(config)
        .envs(scenario.env.iter().map(|(k, v)| (k, v)))
        .env("AWS_ENDPOINT_URL", base)
        .env("DECKARD_WEBHOOK_URL", format!("{base}/__events/{phase}"))
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env_remove("AWS_PROFILE")
        .output()
        .with_context(|| format!("could not run {}", bin.display()))?;
    std::fs::write(out.join("port.log"), [output.stdout, output.stderr].concat())?;
    if !output.status.success() {
        bail!("deckard-headless failed; see {}", out.join("port.log").display());
    }
    Ok(())
}
