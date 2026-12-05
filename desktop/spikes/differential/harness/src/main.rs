//! The differential harness: run the engine and the Rust port on one config against one
//! fake AWS, and diff what each sent to its destination.
//!
//!     harness [--image REF] [--only engine|port] [--port-bin PATH]
//!
//! 1. Serves the fake AWS (`fake_aws`) and an event receiver on one loopback port.
//! 2. Runs the engine image in Docker on the host network, pointed at both, until it has
//!    reported one scan outcome per (source, config), then stops it.
//! 3. Runs the port's `deckard-headless --once` on the same config.
//! 4. Masks what differs run to run (timestamps of the run, random run ids), sorts, and
//!    diffs the two event lists, and the two lists of AWS calls made.
//!
//! Writes everything to `out/` and exits 1 on any difference or any missing fixture.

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
}

fn args() -> Result<Args> {
    let mut image = DEFAULT_IMAGE.to_string();
    let mut only = None;
    let mut port_bin = std::env::current_exe()?.with_file_name("deckard-headless");
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--image" => image = it.next().context("--image needs a value")?,
            "--only" => only = Some(it.next().context("--only needs engine or port")?),
            "--port-bin" => port_bin = it.next().context("--port-bin needs a path")?.into(),
            other => bail!("unknown argument {other}"),
        }
    }
    Ok(Args { image, only, port_bin })
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = args()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let config = root.join("scenarios/discovery.yaml");
    let out = root.join("out");
    std::fs::create_dir_all(&out)?;
    let expected = expected_outcomes(&config)?;

    let state = State {
        fixtures: root.join("fixtures"),
        recorded: Arc::new(Mutex::new(Recorded::default())),
    };
    let app = Router::new()
        .route("/__events/{phase}", post(receive))
        .fallback(fake_aws::handle)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let base = format!("http://127.0.0.1:{port}");
    println!("fake AWS and receiver on {base}; expecting {expected} scan outcome(s) each");

    let run_engine = args.only.as_deref() != Some("port");
    let run_port = args.only.as_deref() != Some("engine");
    if run_engine {
        set_phase(&state, "engine");
        let started = Instant::now();
        engine(&args.image, &config, &base, &state, expected, &out).await?;
        println!("engine done in {:.1}s", started.elapsed().as_secs_f64());
    }
    if run_port {
        set_phase(&state, "port");
        let started = Instant::now();
        port_run(&args.port_bin, &config, &base, &out)?;
        println!("port done in {:.1}s", started.elapsed().as_secs_f64());
    }

    let recorded = state.recorded.lock().unwrap();
    let mut failed = false;
    for phase in ["engine", "port"] {
        let events = normalize::events(recorded.events.get(phase).cloned().unwrap_or_default());
        std::fs::write(out.join(format!("{phase}.events.json")), normalize::pretty(&events))?;
        let mut calls = recorded.calls.get(phase).cloned().unwrap_or_default();
        calls.sort();
        std::fs::write(out.join(format!("{phase}.calls.txt")), calls.join("\n") + "\n")?;
        println!("{phase}: {}", normalize::summary(&events));
    }
    if !recorded.misses.is_empty() {
        failed = true;
        println!("\nFIXTURE MISSES (a missing fixture would pass as a refused part):");
        for miss in &recorded.misses {
            println!("  {miss}");
        }
    }
    if run_engine && run_port {
        for (what, a, b) in [
            ("events", "engine.events.json", "port.events.json"),
            ("AWS calls", "engine.calls.txt", "port.calls.txt"),
        ] {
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
    if failed {
        std::process::exit(1);
    }
    Ok(())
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
    recorded.events.get(phase).map_or(0, |events| {
        events
            .iter()
            .filter(|e| e["event_type"] == "arthur.discovery.scan_outcome")
            .count()
    })
}

/// One outcome per (source, config) pair in the file.
fn expected_outcomes(config: &Path) -> Result<usize> {
    let text = std::fs::read_to_string(config)?;
    let yaml: serde_json::Value = serde_yaml_ng::from_str(&text)?;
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
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

async fn engine(
    image: &str,
    config: &Path,
    base: &str,
    state: &State,
    expected: usize,
    out: &Path,
) -> Result<()> {
    let name = format!("deckard-differential-{}", std::process::id());
    let status = Command::new("docker")
        .args(["run", "-d", "--name", &name, "--network", "host", "--read-only"])
        .args(["--tmpfs", "/tmp", "--user", "65532:65532"])
        .args(["-e", "ML_ENGINE_DISCOVERY_CONFIG=/etc/deckard/discovery.yaml"])
        .args(["-e", &format!("AWS_ENDPOINT_URL={base}")])
        .args(["-e", &format!("DECKARD_WEBHOOK_URL={base}/__events/engine")])
        .args(["-e", "AWS_EC2_METADATA_DISABLED=true"])
        .args(["-v", &format!("{}:/etc/deckard/discovery.yaml:ro", config.display())])
        .arg(image)
        .stdout(Stdio::null())
        .status()?;
    if !status.success() {
        bail!("docker run failed");
    }
    let container = Container(name.clone());
    let deadline = Instant::now() + ENGINE_TIMEOUT;
    let result = loop {
        if outcomes(state, "engine") >= expected {
            break Ok(());
        }
        if Instant::now() > deadline {
            break Err(anyhow::anyhow!("engine did not report {expected} outcomes in time"));
        }
        let running = Command::new("docker")
            .args(["inspect", "-f", "{{.State.Running}}", &name])
            .output()?;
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

fn port_run(bin: &Path, config: &Path, base: &str, out: &Path) -> Result<()> {
    let output = Command::new(bin)
        .args(["--once", "--config"])
        .arg(config)
        .env("AWS_ENDPOINT_URL", base)
        .env("DECKARD_WEBHOOK_URL", format!("{base}/__events/port"))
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
