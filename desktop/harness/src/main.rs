//! The differential harness: run the engine image and `deckard-headless` on one config,
//! against one fake AWS, one fake Google and the same local folders, and diff what each
//! sent to its destination.
//!
//!     deckard-harness [--image REF] [--only engine|port] [--port-bin PATH] [--live]
//!                     [--scenario fixtures|gcp|aws-network|gcp-network|siem]
//!     deckard-harness serve --scenario NAME [--state N] [--port 4599]
//!
//! SERVE MODE runs the fakes alone on a fixed port, for the app or a person to scan
//! against, and switches what they answer at runtime (see `serve`).
//!
//! SCENARIOS. `fixtures`: `scenarios/discovery.yaml`, its aws_bedrock sources answered
//! from `fixtures/aws/` and its local sources reading `fixtures/local/`. `gcp`:
//! `scenarios/gcp/discovery.yaml`, its gcp_vertex sources answered from `fixtures/gcp/`,
//! with service account keys made for the run (see `fake_google` and `proxy`). Then a
//! check of serve mode's scenario switching (`aws-new-agent`, states 1 and 2). With
//! `--live`, also `live`: this machine, scanned now by the osquery spike's scanner into a
//! temporary folder outside the repo, read by one local source. The live scan and what
//! both sides sent from it land in `out/live/`, which git ignores; the temporary folder is
//! removed afterwards.
//!
//! Per scenario:
//! 1. Serves the fake AWS (`fake_aws`), the fake Google (`fake_google`) and an event
//!    receiver on one loopback port, and the TLS-intercepting proxy the engine reaches
//!    Google through on another.
//! 2. Runs the engine image in Docker on the host network, the scenario's folder mounted
//!    at `/etc/deckard` and each local folder at its own path (so a path in a message
//!    reads the same on both sides), until it has reported one scan outcome per
//!    (source, config); then removes the container.
//! 3. Runs `deckard-headless --once` on the same config.
//! 4. Masks what differs run to run, sorts, and diffs the two event lists, and the two
//!    lists of AWS and Google calls made.
//!
//! Writes everything to `out/<scenario>/` and exits 1 on any difference or any missing
//! fixture.

mod fake_aws;
mod fake_elastic;
mod fake_google;
mod fake_splunk;
mod fake_jamf;
mod fake_k8s;
mod fake_dest;
mod fake_vercel;
mod normalize;
mod proxy;
mod serve;
mod siem_tls;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use axum::{
    Json, Router,
    body::Bytes,
    extract::Path as UrlPath,
    http::{HeaderMap, Method, Uri},
    response::Response,
    routing::{get, post},
};
use fake_aws::{Recorded, Roots, State};
use serde_json::Value;

const DEFAULT_IMAGE: &str = "arthurplatform/deckard:0.2.3";
const ENGINE_TIMEOUT: Duration = Duration::from_secs(300);

struct Args {
    image: String,
    only: Option<String>,
    port_bin: PathBuf,
    live: bool,
    scenario: Option<String>,
}

fn args() -> Result<Args> {
    let mut image = DEFAULT_IMAGE.to_string();
    let mut only = None;
    let mut port_bin = std::env::current_exe()?.with_file_name("deckard-headless");
    let mut live = false;
    let mut scenario = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--image" => image = it.next().context("--image needs a value")?,
            "--only" => only = Some(it.next().context("--only needs engine or port")?),
            "--port-bin" => port_bin = it.next().context("--port-bin needs a path")?.into(),
            "--live" => live = true,
            "--scenario" => scenario = Some(it.next().context("--scenario needs a name")?),
            other => bail!("unknown argument {other}"),
        }
    }
    Ok(Args { image, only, port_bin, live, scenario })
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

/// The fakes and the receiver, on one router: Google by host, AWS by signature.
pub fn router(state: State) -> Router {
    Router::new()
        .route("/__events/{phase}", post(receive).get(sent))
        .route("/__scenario", get(serve::current).post(serve::switch))
        .fallback(dispatch)
        .with_state(state)
}

async fn dispatch(
    axum::extract::State(state): axum::extract::State<State>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path_and_query = uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    if let Some((phase, kind, rest)) = fake_dest::dest_request(uri.path()) {
        let query = uri.query().unwrap_or_default().to_string();
        return fake_dest::handle(state, method, phase, kind, rest, query, headers, body).await;
    }
    if let Some((host, path)) = fake_vercel::vercel_request(&path_and_query, &headers) {
        return fake_vercel::handle(state, method, host, path, headers, body).await;
    }
    if let Some((host, path)) = fake_jamf::jamf_request(&path_and_query, &headers) {
        return fake_jamf::handle(state, method, host, path, headers, body).await;
    }
    match fake_google::google_request(&path_and_query, &headers) {
        Some((host, path)) => fake_google::handle(state, method, host, path, headers, body).await,
        None => fake_aws::handle(axum::extract::State(state), method, uri, headers, body).await,
    }
}

/// What the receiver has taken under a phase, for serve mode's users.
async fn sent(
    axum::extract::State(state): axum::extract::State<State>,
    UrlPath(phase): UrlPath<String>,
) -> Json<Value> {
    Json(Value::Array(state.recorded.lock().unwrap().events.get(&phase).cloned().unwrap_or_default()))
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
    if std::env::args().nth(1).as_deref() == Some("serve") {
        return serve::main(std::env::args().skip(2).collect()).await;
    }
    let args = args()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    let desktop = root.parent().context("the harness sits in the workspace")?.to_path_buf();

    let roots = Roots { aws: vec![root.join("fixtures/aws")], gcp: vec![root.join("fixtures/gcp")] };
    let state = State { roots: Arc::new(RwLock::new(roots)), recorded: Arc::new(Mutex::new(Recorded::default())) };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let app = router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let base = format!("http://127.0.0.1:{port}");
    println!("fake AWS, fake Google and receiver on {base}");

    let tls = proxy::make_tls(&root.join("out/tls"))?;
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let proxy_port = proxy_listener.local_addr()?.port();
    let proxied = router(state.clone());
    let tls = Arc::new(tls);
    let serving = tls.clone();
    tokio::spawn(async move { proxy::serve(proxy_listener, &serving, proxied).await });
    let google = Google { proxy: format!("http://127.0.0.1:{proxy_port}"), ca: tls.ca.clone() };

    let k8s = fake_k8s::start(&root.join("out/k8s-tls"), root.join("fixtures/k8s"), state.clone()).await?;
    println!("fake Kubernetes on {k8s}");

    let local = root.join("fixtures/local");
    let keys = root.join("out/gcp-keys");
    proxy::make_service_accounts(&keys)?;
    let mut scenarios = vec![
        Scenario {
            name: "fixtures",
            dir: root.join("scenarios"),
            mounts: vec![local.clone()],
            env: vec![("HARNESS_LOCAL".into(), local.display().to_string())],
        },
        Scenario {
            name: "gcp",
            dir: root.join("scenarios/gcp"),
            mounts: vec![keys.clone()],
            env: vec![
                ("HARNESS_KEYS".into(), keys.display().to_string()),
                ("GOOGLE_APPLICATION_CREDENTIALS".into(), keys.join("adc.json").display().to_string()),
                ("ARTHUR_ENGINE_GCP_VERTEX_ALLOW_ADC".into(), "true".into()),
            ],
        },
        Scenario { name: "ec2", dir: root.join("scenarios/ec2"), mounts: vec![], env: vec![] },
        Scenario {
            name: "gce",
            dir: root.join("scenarios/gce"),
            mounts: vec![keys.clone()],
            env: vec![("HARNESS_KEYS".into(), keys.display().to_string())],
        },
        Scenario { name: "jamf", dir: root.join("scenarios/jamf"), mounts: vec![], env: vec![] },
        Scenario {
            name: "aws_containers",
            dir: root.join("scenarios/aws_containers"),
            mounts: Vec::new(),
            env: Vec::new(),
        },
        Scenario {
            name: "gcp_containers",
            dir: root.join("scenarios/gcp_containers"),
            mounts: vec![keys.clone()],
            env: vec![
                ("HARNESS_KEYS".into(), keys.display().to_string()),
                ("GOOGLE_APPLICATION_CREDENTIALS".into(), keys.join("adc.json").display().to_string()),
                ("ARTHUR_ENGINE_GCP_CONTAINERS_ALLOW_ADC".into(), "true".into()),
            ],
        },
        Scenario { name: "vercel", dir: root.join("scenarios/vercel"), mounts: Vec::new(), env: Vec::new() },
    ];
    // The network and SIEM scenarios: CloudWatch Logs and STS through the fake AWS,
    // Cloud Logging and Cloud Run through the fake Google, and Splunk and Elasticsearch
    // over HTTPS with a CA of their own (see `siem_tls`).
    let siem_dir = root.join("out/siem-tls");
    let (named, noname) = siem_tls::make(&siem_dir)?;
    let mut siem_ports = Vec::new();
    for config in [named, noname] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        siem_ports.push(listener.local_addr()?.port());
        let app = siem_tls::router(state.clone());
        tokio::spawn(async move { siem_tls::serve(listener, config, app).await });
    }
    scenarios.extend([
        Scenario { name: "aws-network", dir: root.join("scenarios/aws-network"), mounts: Vec::new(), env: Vec::new() },
        Scenario {
            name: "gcp-network",
            dir: root.join("scenarios/gcp-network"),
            mounts: vec![keys.clone()],
            env: vec![("HARNESS_KEYS".into(), keys.display().to_string())],
        },
        Scenario {
            name: "siem",
            dir: root.join("scenarios/siem"),
            mounts: vec![siem_dir.clone()],
            env: vec![
                ("HARNESS_SIEM".into(), siem_dir.display().to_string()),
                ("HARNESS_SIEM_PORT".into(), siem_ports[0].to_string()),
                ("HARNESS_SIEM_NONAME_PORT".into(), siem_ports[1].to_string()),
            ],
        },
    ]);
    // Each destination type, on both sides, against the same receivers (`fake_dest`).
    for name in ["dest-webhook", "dest-webhook-down", "dest-elasticsearch", "dest-splunk"] {
        scenarios.push(Scenario {
            name,
            dir: root.join("scenarios").join(name),
            mounts: vec![local.clone()],
            env: vec![("HARNESS_LOCAL".into(), local.display().to_string())],
        });
    }
    scenarios.retain(|s| args.scenario.as_deref().is_none_or(|only| only == s.name));
    let mut _live_scan = None;
    if args.live {
        let (scenario, scan) = live(&desktop, &root.join("out/live"))?;
        scenarios.push(scenario);
        _live_scan = Some(scan);
    }

    let mut failed = false;
    for scenario in &scenarios {
        println!("\n== {} ==", scenario.name);
        failed |= run(&args, scenario, &base, &google, &state, &root.join("out").join(scenario.name)).await?;
    }
    if args.scenario.is_none() && args.only.as_deref() != Some("engine") {
        println!("\n== serve: aws-new-agent ==");
        failed |= serve::check(&args.port_bin, &root, &base, &state).await?;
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

/// How the engine reaches the fake Google: through the proxy, trusting its CA.
struct Google {
    proxy: String,
    ca: PathBuf,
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
async fn run(args: &Args, scenario: &Scenario, base: &str, google: &Google, state: &State, out: &Path) -> Result<bool> {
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
        engine(&args.image, scenario, base, google, state, &engine_phase, expected, out).await?;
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
        if let Some(other) = recorded.other.get(phase).filter(|o| !o.is_empty()) {
            println!("{side} also called (answered 404, not compared): {}", other.join(", "));
        }
        if (side == "engine" && run_engine || side == "port" && run_port)
            && normalize::outcomes(&events) != expected
        {
            failed = true;
            println!("{side} sent {} scan outcome(s), not {expected}", normalize::outcomes(&events));
        }
    }
    if run_engine && run_port {
        for (what, a, b) in
            [("events", "engine.events.json", "port.events.json"), ("calls", "engine.calls.txt", "port.calls.txt")]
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

#[allow(clippy::too_many_arguments)]
async fn engine(
    image: &str,
    scenario: &Scenario,
    base: &str,
    google: &Google,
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
        .args(["-e", &format!("HTTPS_PROXY={}", google.proxy)])
        .args(["-e", "NO_PROXY=127.0.0.1,localhost"])
        .args(["-e", &format!("SSL_CERT_FILE={}", google.ca.display())])
        .args(["-e", &format!("REQUESTS_CA_BUNDLE={}", google.ca.display())])
        .args(["-v", &format!("{0}:{0}:ro", google.ca.display())])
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
    let mut command = Command::new(bin);
    // Nothing of this machine's own Google or AWS login reaches the port.
    for var in ["GOOGLE_APPLICATION_CREDENTIALS", "CLOUDSDK_CONFIG", "ARTHUR_ENGINE_GCP_VERTEX_ALLOW_ADC", "ARTHUR_ENGINE_AWS_BEDROCK_ALLOW_DEFAULT_CREDENTIALS"] {
        command.env_remove(var);
    }
    for var in ["ARTHUR_ENGINE_GCP_NETWORK_ALLOW_ADC", "ARTHUR_ENGINE_AWS_NETWORK_ALLOW_DEFAULT_CREDENTIALS"] {
        command.env_remove(var);
    }
    let output = command
        .args(["--once", "--config"])
        .arg(config)
        .envs(scenario.env.iter().map(|(k, v)| (k, v)))
        .env("AWS_ENDPOINT_URL", base)
        .env("DECKARD_WEBHOOK_URL", format!("{base}/__events/{phase}"))
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("DECKARD_TEST_GOOGLE_ENDPOINT", base)
        .env_remove("AWS_PROFILE")
        .output()
        .with_context(|| format!("could not run {}", bin.display()))?;
    std::fs::write(out.join("port.log"), [output.stdout, output.stderr].concat())?;
    if !output.status.success() {
        bail!("deckard-headless failed; see {}", out.join("port.log").display());
    }
    Ok(())
}
