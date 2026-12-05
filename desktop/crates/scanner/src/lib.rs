//! This machine's scan, as the desktop app runs it: the bundled `osqueryi`, driven by
//! ai-detection-spec's own runner (`bin/discover`), writing the folder the engine's `local`
//! source reads.
//!
//! Deckard writes no SQL. The queries, the per-branch bounds and the status line are the
//! spec's; this crate finds the bundled files, runs the runner, bounds it, and checks what
//! it wrote. That is the same split as the collector's driver in arthur-engine
//! (`integrations/endpoint-ai-discovery/tools/build-collector.py`), which runs
//! `discover --write inventory.json --status status.txt`; so is the mode used here.
//!
//! The output folder holds the `local` connector's contract:
//!
//!   inventory.json   the runner's payload: a JSON array of evidence rows
//!   machine.json     {device_id, hostname, platform, os_version}
//!   status.txt       the runner's one-line health summary
//!
//! A failed scan leaves the previous folder alone: everything is written to a staging
//! folder beside it and renamed in only once the run succeeded and its output parsed.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const INVENTORY_FILE: &str = "inventory.json";
pub const MACHINE_FILE: &str = "machine.json";
pub const STATUS_FILE: &str = "status.txt";

/// Where the bundled files are. In an app bundle both sit beside the executable; see
/// `Bundle::locate`.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// The vendored ai-detection-spec tree: `bin/discover`, `dist/*.sql`, `VERSION`.
    pub spec_root: PathBuf,
    /// The bundled osquery binary, named `osqueryi` (osquery picks shell mode from argv[0]).
    pub osqueryi: PathBuf,
}

impl Bundle {
    /// Look for the bundle relative to the running executable, the way an installed app
    /// would find its resources:
    ///
    ///   Linux package    <prefix>/bin/deckard        <prefix>/lib/deckard/{osquery,ai-detection-spec}
    ///   macOS .app       Contents/MacOS/deckard      Contents/Resources/{osquery,ai-detection-spec}
    ///
    /// `DECKARD_RESOURCES` overrides both, for development.
    pub fn locate() -> Result<Self, ScanError> {
        let mut candidates = Vec::new();
        if let Some(dir) = std::env::var_os("DECKARD_RESOURCES") {
            candidates.push(PathBuf::from(dir));
        }
        let exe = std::env::current_exe().map_err(|e| ScanError::Bundle(format!("cannot find own executable: {e}")))?;
        let exe = exe.canonicalize().unwrap_or(exe);
        if let Some(bin) = exe.parent() {
            candidates.push(bin.join("../lib/deckard"));
            candidates.push(bin.join("../Resources"));
        }
        // A development build run from the workspace finds the checked-in resources.
        #[cfg(debug_assertions)]
        candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/resources"));
        for dir in &candidates {
            let b = Self::at(dir);
            if b.spec_root.join("bin/discover").is_file() {
                return Ok(b);
            }
        }
        Err(ScanError::Bundle(format!(
            "no ai-detection-spec runner found in any of: {}",
            candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
        )))
    }

    pub fn at(resources: &Path) -> Self {
        Self {
            spec_root: resources.join("ai-detection-spec"),
            osqueryi: resources.join("osquery/osqueryi"),
        }
    }

    /// The runner falls back to any `osqueryi` on PATH or in osquery's install locations
    /// when `OSQI` is not executable. The app must never scan with a different osquery than
    /// the one it ships, so it checks first and fails instead.
    fn check(&self) -> Result<(), ScanError> {
        let discover = self.spec_root.join("bin/discover");
        if !discover.is_file() {
            return Err(ScanError::Bundle(format!("{} is missing", discover.display())));
        }
        match fs::metadata(&self.osqueryi) {
            Ok(m) if m.is_file() && is_executable(&m) => Ok(()),
            Ok(_) => Err(ScanError::Bundle(format!("{} is not an executable file", self.osqueryi.display()))),
            Err(e) => Err(ScanError::Bundle(format!("bundled osqueryi at {}: {e}", self.osqueryi.display()))),
        }
    }

    /// Check the runner against the `SHA256SUMS` it was vendored with, so a damaged or
    /// edited install fails as one instead of scanning with different queries.
    pub fn verify(&self) -> Result<(), ScanError> {
        use sha2::{Digest, Sha256};
        let sums = self.spec_root.join("SHA256SUMS");
        let text = fs::read_to_string(&sums)
            .map_err(|e| ScanError::Bundle(format!("{}: {e}", sums.display())))?;
        let mut checked = 0;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let (want, name) = line
                .split_once("  ")
                .ok_or_else(|| ScanError::Bundle(format!("unreadable line in SHA256SUMS: {line:?}")))?;
            let path = self.spec_root.join(name.trim_start_matches("./"));
            let bytes = fs::read(&path).map_err(|e| ScanError::Bundle(format!("{}: {e}", path.display())))?;
            let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            if got != want {
                return Err(ScanError::Bundle(format!("{} does not match its checksum", path.display())));
            }
            checked += 1;
        }
        if checked == 0 {
            return Err(ScanError::Bundle("SHA256SUMS lists no files".into()));
        }
        Ok(())
    }

    pub fn spec_version(&self) -> Option<String> {
        let text = fs::read_to_string(self.spec_root.join("VERSION")).ok()?;
        let field = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
        };
        Some(format!("{} ({})", field("ref")?, field("sha").unwrap_or_default().chars().take(12).collect::<String>()))
    }
}

fn is_executable(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[derive(Debug)]
pub enum ScanError {
    /// The app's own files are missing or broken: an install problem, not the machine's.
    Bundle(String),
    /// The runner could not be started.
    Spawn(io::Error),
    /// The runner exceeded the overall bound and was killed with everything it started.
    TimedOut { after: Duration, stderr_tail: String },
    /// The runner exited non-zero: per the collector, only an inability to collect does.
    Failed { status: ExitStatus, stderr_tail: String },
    /// The runner exited 0 but did not leave a usable payload or status line.
    Malformed(String),
    Io(io::Error),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle(m) => write!(f, "Deckard's bundled scanner is incomplete: {m}"),
            Self::Spawn(e) => write!(f, "could not start the scan: {e}"),
            Self::TimedOut { after, stderr_tail } => {
                write!(f, "the scan did not finish within {}s and was stopped", after.as_secs())?;
                tail(f, stderr_tail)
            }
            Self::Failed { status, stderr_tail } => {
                write!(f, "the scan failed ({status})")?;
                tail(f, stderr_tail)
            }
            Self::Malformed(m) => write!(f, "the scan's output could not be used: {m}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

fn tail(f: &mut fmt::Formatter<'_>, s: &str) -> fmt::Result {
    if s.trim().is_empty() { Ok(()) } else { write!(f, ": {}", s.trim()) }
}

impl std::error::Error for ScanError {}

impl From<io::Error> for ScanError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// One evidence row, as the spec's runner emits it. Field names are the wire format the
/// engine's `discovery.endpoint.records` reads; nothing here interprets them.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Row {
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub loc: String,
    #[serde(default)]
    pub ver: String,
    #[serde(default)]
    pub extra: String,
    #[serde(default)]
    pub perms: String,
}

/// The runner's status line: `ok 2026-12-05T06:14:26Z rows=833 browser=ok containers=ok ...`.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// `ok` or `degraded`.
    pub state: String,
    pub at: String,
    pub rows: Option<u64>,
    /// Each branch and what it said: `ok`, `absent`, `timeout:6`, `unreadable:...`.
    pub branches: BTreeMap<String, String>,
}

impl Status {
    pub fn parse(line: &str) -> Result<Self, ScanError> {
        let mut words = line.split_whitespace();
        let state = words.next().ok_or_else(|| ScanError::Malformed("empty status line".into()))?;
        let at = words.next().ok_or_else(|| ScanError::Malformed(format!("status line without a time: {line:?}")))?;
        let mut rows = None;
        let mut branches = BTreeMap::new();
        for w in words {
            let Some((k, v)) = w.split_once('=') else {
                return Err(ScanError::Malformed(format!("unexpected status word {w:?}")));
            };
            if k == "rows" {
                rows = v.parse().ok();
            } else {
                branches.insert(k.to_string(), v.to_string());
            }
        }
        Ok(Self { state: state.to_string(), at: at.to_string(), rows, branches })
    }

    /// Branches that did not look: everything but `ok` and `absent` (`absent` is a fact
    /// about the machine, e.g. no Docker, not a failure to look).
    pub fn blind_spots(&self) -> impl Iterator<Item = (&String, &String)> {
        self.branches.iter().filter(|(_, v)| *v != "ok" && *v != "absent")
    }
}

/// Who this machine is, for `machine.json`. `device_id` must be stable for as long as the
/// machine is: it is the left half of every agent's external_id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Machine {
    pub device_id: String,
    pub hostname: String,
    pub platform: String,
    pub os_version: String,
}

impl Machine {
    /// This machine, by the id the OS gives it (`/etc/machine-id`, or the macOS
    /// IOPlatformUUID). Fails when the OS gives none.
    pub fn this() -> Result<Self, ScanError> {
        Self::this_or(None)
    }

    /// As [`Machine::this`], but when the OS gives no id (a container, a minimal system
    /// without systemd or D-Bus) use the one kept in `fallback`, minting it there on first
    /// use, so the id stays stable from one scan to the next.
    pub fn this_or(fallback: Option<&Path>) -> Result<Self, ScanError> {
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            "linux" => "linux",
            other => return Err(ScanError::Bundle(format!("{other} is not supported yet"))),
        };
        let device_id = match (device_id(platform), fallback) {
            (Ok(id), _) => id,
            (Err(_), Some(file)) => fallback_device_id(file)?,
            (Err(e), None) => return Err(e),
        };
        Ok(Self {
            device_id,
            hostname: hostname(),
            platform: platform.to_string(),
            os_version: os_version(platform),
        })
    }
}

fn device_id(platform: &str) -> Result<String, ScanError> {
    let id = if platform == "darwin" {
        // IOPlatformUUID, as scan-local.sh reads it.
        let out = Command::new("/usr/sbin/ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find(|l| l.contains("IOPlatformUUID"))
            .and_then(|l| l.split('"').nth(3))
            .unwrap_or_default()
            .to_string()
    } else {
        ["/etc/machine-id", "/var/lib/dbus/machine-id"]
            .iter()
            .find_map(|p| fs::read_to_string(p).ok())
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    if id.is_empty() {
        return Err(ScanError::Malformed("could not read this machine's id".into()));
    }
    Ok(id)
}

/// The id kept in `file`, or a new random one written there (32 hex digits, the shape of a
/// machine-id). Written to a temporary file and renamed, so a crash never leaves half an id.
fn fallback_device_id(file: &Path) -> Result<String, ScanError> {
    if let Ok(text) = fs::read_to_string(file) {
        let id = text.trim();
        if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(id.to_ascii_lowercase());
        }
    }
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .map_err(|e| ScanError::Malformed(format!("could not make an id for this machine: {e}")))?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, format!("{id}\n"))?;
    fs::rename(&tmp, file)?;
    Ok(id)
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: buf is valid for its length; gethostname NUL-terminates on success.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn os_version(platform: &str) -> String {
    if platform == "darwin" {
        return Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
    }
    fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The bound on the whole run. The runner bounds its own container branch; this is the
    /// backstop for everything else, since osquery has no per-query timeout.
    pub timeout: Duration,
    /// Where to keep a minted device id when the OS gives none; see [`Machine::this_or`].
    /// None fails such a scan instead.
    pub fallback_device_id: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(120), fallback_device_id: None }
    }
}

/// What one successful scan produced.
#[derive(Debug)]
pub struct Scan {
    pub rows: Vec<Row>,
    pub status: Status,
    pub machine: Machine,
    pub elapsed: Duration,
    /// The largest resident set among the processes the run started, in KiB, from
    /// getrusage(RUSAGE_CHILDREN). Cumulative over the life of this process.
    pub peak_child_rss_kib: i64,
}

impl Scan {
    pub fn kinds(&self) -> BTreeMap<&str, usize> {
        let mut m = BTreeMap::new();
        for r in &self.rows {
            *m.entry(r.kind.as_str()).or_default() += 1;
        }
        m
    }
}

/// Scan this machine into `out` (created if needed), keeping the previous scan there if
/// this one fails.
pub fn scan(bundle: &Bundle, out: &Path, opts: &Options) -> Result<Scan, ScanError> {
    bundle.check()?;
    bundle.verify()?;
    let machine = Machine::this_or(opts.fallback_device_id.as_deref())?;
    fs::create_dir_all(out)?;
    let parent = out.parent().unwrap_or(Path::new("."));
    let stage = tempdir_in(parent, ".scan-")?;
    let result = run_into(bundle, &stage, &machine, opts);
    match result {
        Ok(scan) => {
            for f in [INVENTORY_FILE, STATUS_FILE, MACHINE_FILE] {
                fs::rename(stage.join(f), out.join(f))?;
            }
            let _ = fs::remove_dir_all(&stage);
            Ok(scan)
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&stage);
            Err(e)
        }
    }
}

fn run_into(bundle: &Bundle, stage: &Path, machine: &Machine, opts: &Options) -> Result<Scan, ScanError> {
    let inventory = stage.join(INVENTORY_FILE);
    let status_path = stage.join(STATUS_FILE);
    let work = stage.join("tmp");
    fs::create_dir_all(&work)?;

    let mut cmd = Command::new("/bin/bash");
    cmd.arg(bundle.spec_root.join("bin/discover"))
        .arg("--write")
        .arg(&inventory)
        .arg("--status")
        .arg(&status_path)
        .env("OSQI", &bundle.osqueryi)
        // The runner makes its working directory under TMPDIR; keep it in our stage so a
        // killed run leaves nothing behind in /tmp.
        .env("TMPDIR", &work)
        .stdin(Stdio::null())
        // --write also prints the payload; we read the file instead.
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        // Its own process group, so a timeout kills osqueryi and every helper with it.
        .process_group(0);

    let started = Instant::now();
    let mut child = cmd.spawn().map_err(ScanError::Spawn)?;
    let pgid = child.id() as libc::pid_t;
    let mut stderr = child.stderr.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let status = loop {
        if let Some(st) = child.try_wait()? {
            break Some(st);
        }
        if started.elapsed() >= opts.timeout {
            // SAFETY: plain syscalls on a process group we created.
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            std::thread::sleep(Duration::from_millis(500));
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let elapsed = started.elapsed();
    let stderr_text = reader.join().unwrap_or_default();
    let stderr_tail = last_lines(&stderr_text, 8);

    let status = match status {
        None => return Err(ScanError::TimedOut { after: opts.timeout, stderr_tail }),
        Some(s) if !s.success() => return Err(ScanError::Failed { status: s, stderr_tail }),
        Some(s) => s,
    };
    let _ = status;

    let raw = fs::read(&inventory)
        .map_err(|e| ScanError::Malformed(format!("no {INVENTORY_FILE} written: {e}")))?;
    let rows: Vec<Row> = serde_json::from_slice(&raw)
        .map_err(|e| ScanError::Malformed(format!("{INVENTORY_FILE} is not an array of rows: {e}")))?;
    let line = fs::read_to_string(&status_path)
        .map_err(|e| ScanError::Malformed(format!("no {STATUS_FILE} written: {e}")))?;
    let parsed = Status::parse(line.lines().next().unwrap_or(""))?;

    let machine_json = serde_json::to_vec(machine).expect("serializable");
    fs::write(stage.join(MACHINE_FILE), machine_json)?;
    let _ = fs::remove_dir_all(&work);

    Ok(Scan { rows, status: parsed, machine: machine.clone(), elapsed, peak_child_rss_kib: peak_child_rss_kib() })
}

/// The agents the spec's own signatures match in a written payload: `discover --names
/// --cache`. Runs no queries. Matching on the device is what the collector refuses for
/// fleets (the engine matches against the catalog); M1's `classify` crate replaces this.
pub fn names(bundle: &Bundle, inventory: &Path) -> Result<String, ScanError> {
    bundle.check()?;
    let out = Command::new("/bin/bash")
        .arg(bundle.spec_root.join("bin/discover"))
        .args(["--names", "--cache"])
        .arg(inventory)
        .env("OSQI", &bundle.osqueryi)
        .stdin(Stdio::null())
        .output()
        .map_err(ScanError::Spawn)?;
    if !out.status.success() {
        return Err(ScanError::Failed {
            status: out.status,
            stderr_tail: last_lines(&String::from_utf8_lossy(&out.stderr), 8),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn peak_child_rss_kib() -> i64 {
    // SAFETY: getrusage fills the struct we pass.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut ru) };
    // KiB on Linux, bytes on macOS.
    if cfg!(target_os = "macos") { ru.ru_maxrss / 1024 } else { ru.ru_maxrss }
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn tempdir_in(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    for i in 0..100u32 {
        let p = parent.join(format!("{prefix}{}-{i}", std::process::id()));
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("could not create a staging folder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ok_status() {
        let s = Status::parse("ok 2026-12-05T06:14:26Z rows=833 browser=ok containers=absent systemd=ok").unwrap();
        assert_eq!(s.state, "ok");
        assert_eq!(s.rows, Some(833));
        assert_eq!(s.branches.len(), 3);
        assert_eq!(s.blind_spots().count(), 0);
    }

    #[test]
    fn degraded_status_names_its_blind_spots() {
        let s = Status::parse("degraded 2026-10-05T13:20:11Z rows=612 apps=ok containers=timeout:6").unwrap();
        let b: Vec<_> = s.blind_spots().collect();
        assert_eq!(b, vec![(&"containers".to_string(), &"timeout:6".to_string())]);
    }

    #[test]
    fn rejects_garbage_status() {
        assert!(Status::parse("").is_err());
        assert!(Status::parse("ok 2026 rows=1 nonsense").is_err());
    }
}

#[cfg(test)]
mod fallback_id_tests {
    use super::*;

    #[test]
    fn a_minted_id_is_kept_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/device-id");
        let first = fallback_device_id(&file).unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(fallback_device_id(&file).unwrap(), first, "the same id on the next scan");
        assert_eq!(fs::read_to_string(&file).unwrap().trim(), first);
    }

    #[test]
    fn a_damaged_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("device-id");
        fs::write(&file, "not an id").unwrap();
        let id = fallback_device_id(&file).unwrap();
        assert_eq!(id.len(), 32);
        assert_eq!(fallback_device_id(&file).unwrap(), id);
    }
}
