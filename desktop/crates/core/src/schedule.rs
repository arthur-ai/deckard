//! M2 CONTRACT: the scheduler the app runs, ported from `standalone/agent.py`.
//!
//! The engine fork implements this module; the app fork calls it. Fields may be added
//! (with defaults) and methods added; nothing here changes shape without both sides.
//!
//! Semantics are the engine's: every (source, config) pair is due at start (or one
//! interval in, without `run_on_start`), then one interval after each run starts; a pair
//! already running isn't started twice; a run past `scan_timeout` is told to stop and
//! gives up its slot, but is not started again until it ends; due pairs start most
//! overdue first, as many as `max_concurrent_scans` allows. The config file (and every
//! file and stored secret it names) is checked every few seconds and applied as
//! `agent.py` applies it: a new pair is due now, a changed one is due now unless it is
//! running (its next run uses the change), a removed one is told to stop, and a change to
//! `schedule`, `destination` or `emit_scan_outcomes` is reported as needing a restart
//! rather than half-applied. A file that can't be used is reported, and scanning goes on
//! with what was loaded. On shutdown each scan is told to stop at its connector's next
//! safe point and given `SHUTDOWN_GRACE` to finish; one still running then is left
//! behind.
//!
//! Scans run through the connectors registered with `registry::register` (the app calls
//! `deckard_connectors::register()` once at startup).
//!
//! ADDED FOR THE APP: `pre_scan` hooks per vendor (the app runs the bundled scanner before
//! each `local` scan; a hook's error fails that scan, reported as `PreScanError`), and
//! `Notice`s in place of the engine's control API.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::config::{self, AppConfig, Destination, Scan, Schedule};
use crate::registry;
use crate::scan::{self, ScanError};
use crate::secrets::SecretStore;
use crate::{Event, Sink, SinkError};

/// `TICK_SECONDS`: how often the loop looks for a due scan.
pub const TICK: Duration = Duration::from_secs(1);
/// `SHUTDOWN_GRACE_SECONDS`.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(15);
/// `RELOAD_CHECK_SECONDS`: how often the config file is checked for a change.
pub const RELOAD_CHECK: Duration = Duration::from_secs(5);
/// `RESTART_ONLY`: what a reloaded config cannot change without a restart.
pub const RESTART_ONLY: [&str; 3] = ["schedule", "destination", "emit_scan_outcomes"];

/// One (source, config) pair.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScanKey {
    pub source_id: String,
    pub config_name: String,
}

impl ScanKey {
    fn of(scan: &Scan) -> Self {
        ScanKey { source_id: scan.source_id.clone(), config_name: scan.config_name.clone() }
    }
}

#[derive(Debug, Clone)]
pub enum ScanState {
    /// Running, or (`ScanStatus::stopping`) past `scan_timeout` or removed, told to stop
    /// and not yet ended.
    Running { started_at: DateTime<Utc> },
    Waiting { next_at: DateTime<Utc> },
    /// Due now, waiting for room.
    Due,
}

#[derive(Debug, Clone)]
pub struct ScanStatus {
    pub key: ScanKey,
    pub source_name: String,
    pub vendor: String,
    pub state: ScanState,
    /// The last run's `scan_outcome` event, if any run has finished since start.
    pub last_outcome: Option<Event>,
    /// Running, but told to stop (past `scan_timeout`): the engine's `stopping`.
    pub stopping: bool,
    /// When the current or last run started.
    pub last_started_at: Option<DateTime<Utc>>,
}

/// What the scheduler tells the app, from its own threads.
#[derive(Debug, Clone)]
pub enum Notice {
    ConfigApplied,
    /// The changed file could not be used; the scheduler keeps what it had.
    ConfigRejected(String),
    /// A change that only takes effect after a restart, as the engine reports it.
    NeedsRestart(String),
    ScanStarted(ScanKey),
    /// Carries the outcome event the scan published.
    ScanFinished(ScanKey, Event),
}

/// Runs before a scan of `vendor` starts; an error fails that scan with this message.
/// The app uses it to run the bundled scanner before every `local` scan.
pub type PreScan = Arc<dyn Fn(&ScanKey) -> Result<(), String> + Send + Sync>;

pub struct Options {
    pub config_path: PathBuf,
    /// Where every scan publishes. The app passes a fan-out: the local store, plus the
    /// config's destination when it has one.
    pub sink: Box<dyn Sink>,
    pub secrets: Arc<dyn SecretStore>,
    pub notices: Sender<Notice>,
    /// Keyed by vendor, e.g. "local".
    pub pre_scan: Vec<(String, PreScan)>,
}

#[derive(Debug, Clone)]
pub struct ScheduleError(pub String);

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ScheduleError {}

/// The scheduler's sense of time: a monotonic clock in seconds, and the wall clock for
/// what it reports. Tests drive a `ManualClock`.
pub trait Clock: Send + Sync {
    fn now(&self) -> f64;
    fn wall(&self) -> DateTime<Utc>;
}

pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
    fn wall(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// A clock that moves only when told to.
pub struct ManualClock {
    now: Mutex<f64>,
    wall_at_zero: DateTime<Utc>,
}

impl Default for ManualClock {
    fn default() -> Self {
        ManualClock { now: Mutex::new(0.0), wall_at_zero: Utc::now() }
    }
}

impl ManualClock {
    pub fn advance(&self, seconds: f64) {
        *lock(&self.now) += seconds;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> f64 {
        *lock(&self.now)
    }
    fn wall(&self) -> DateTime<Utc> {
        self.wall_at_zero + chrono::Duration::milliseconds((self.now() * 1000.0) as i64)
    }
}

/// Runs one scan to its outcome payload and never panics: (scan, sink, emit, stop check).
pub type Runner = Arc<dyn Fn(&Scan, &mut dyn Sink, bool, registry::StopCheck<'_>) -> Value + Send + Sync>;

/// What tests change: the clock, the runner, and whether a loop thread runs (without one,
/// the test calls `tick` and `check_config` itself).
pub struct Testing {
    pub clock: Arc<dyn Clock>,
    pub runner: Option<Runner>,
    pub run_loop: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One run's thread, and whether it has ended.
struct Run {
    done: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// `_Slot`: one (source, config) pair's place in the schedule.
struct Slot {
    scan: Scan,
    next_due: f64,
    run: Option<Run>,
    /// When the current run passes scan_timeout, and the stop flag it was handed.
    deadline: f64,
    stop: Arc<AtomicBool>,
    timed_out: bool,
    started_at: Option<DateTime<Utc>>,
    last_outcome: Arc<Mutex<Option<Event>>>,
}

impl Slot {
    fn new(scan: Scan, next_due: f64) -> Self {
        Slot {
            scan,
            next_due,
            run: None,
            deadline: 0.0,
            stop: Arc::new(AtomicBool::new(false)),
            timed_out: false,
            started_at: None,
            last_outcome: Arc::new(Mutex::new(None)),
        }
    }

    fn alive(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !r.done.load(Ordering::SeqCst))
    }

    /// Alive and still holding a slot: a run past its timeout gives its slot up.
    fn running(&self) -> bool {
        self.alive() && !self.timed_out
    }

    fn name(&self) -> String {
        format!("{}/{}", self.scan.source_name, self.scan.config_name)
    }
}

/// What a reload may not change without a restart, as loaded at start.
struct Fixed {
    schedule: Schedule,
    destination: Option<Destination>,
    emit_scan_outcomes: bool,
}

struct State {
    slots: Vec<Slot>,
    /// Pairs removed from the config while running, kept so shutdown can wait for them.
    retired: Vec<Slot>,
}

struct ReloadState {
    fingerprint: String,
    next_check: f64,
    /// Why the file as it is now could not be used, or None if it is what is running.
    error: Option<String>,
    restart_required: Vec<String>,
}

struct Shared {
    config_path: PathBuf,
    fixed: Fixed,
    state: Mutex<State>,
    reload: Mutex<ReloadState>,
    stopping: AtomicBool,
    wake: (Mutex<()>, Condvar),
    sink: Arc<Mutex<Box<dyn Sink>>>,
    secrets: Arc<dyn SecretStore>,
    notices: Mutex<Sender<Notice>>,
    pre_scan: BTreeMap<String, PreScan>,
    clock: Arc<dyn Clock>,
    runner: Runner,
}

pub struct Scheduler {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// Every scan thread publishes through one sink, a batch at a time.
struct SharedSink(Arc<Mutex<Box<dyn Sink>>>);

impl Sink for SharedSink {
    fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
        lock(&self.0).publish(events)
    }
}

fn registered_runner() -> Runner {
    Arc::new(|scan: &Scan, sink: &mut dyn Sink, emit: bool, stop: registry::StopCheck<'_>| match registry::get() {
        Some(connectors) => connectors.run(scan, sink, emit, stop),
        None => {
            let publisher = scan::start(scan, sink);
            scan::finish(publisher, Err(ScanError::Configuration(registry::NOT_REGISTERED.into())), emit)
        }
    })
}

fn load(path: &std::path::Path, secrets: &dyn SecretStore) -> Result<Option<AppConfig>, String> {
    config::load_with(path, &registry::sensitive_fields, Some(secrets)).map_err(|e| e.to_string())
}

impl Scheduler {
    /// Load the config and start scanning on background threads. An unusable config at
    /// start is an error; later changes are reported as notices.
    pub fn start(options: Options) -> Result<Self, ScheduleError> {
        if registry::get().is_none() {
            return Err(ScheduleError(registry::NOT_REGISTERED.into()));
        }
        Self::start_with(options, Testing { clock: Arc::new(SystemClock::default()), runner: None, run_loop: true })
    }

    /// `start`, with the clock and runner given.
    pub fn start_with(options: Options, testing: Testing) -> Result<Self, ScheduleError> {
        let Options { config_path, sink, secrets, notices, pre_scan } = options;
        crate::sources::set_current_config(&config_path);
        // The fingerprint first: taken after the load, it could describe an edit made in
        // between, which would then never be reloaded.
        let fingerprint = config::fingerprint(&config_path, Some(secrets.as_ref()));
        let config = load(&config_path, secrets.as_ref())
            .map_err(ScheduleError)?
            .ok_or_else(|| ScheduleError(format!("Discovery config {} says enabled: false", config_path.display())))?;
        let clock = testing.clock;
        let now = clock.now();
        let first_due = if config.schedule.run_on_start { now } else { now + config.schedule.interval.as_secs_f64() };
        log::info!(
            "Standalone discovery: {} scan(s) every {}, at most {} at once{}",
            config.scans.len(),
            config::timedelta(config.schedule.interval),
            config.schedule.max_concurrent_scans,
            match &config.destination {
                Some(Destination::Webhook { .. }) => ", sending to webhook",
                Some(Destination::Elasticsearch { .. }) => ", sending to elasticsearch",
                Some(Destination::SplunkHec { .. }) => ", sending to splunk_hec",
                Some(Destination::Csv { .. }) => ", sending to csv",
                None => "",
            }
        );
        let shared = Arc::new(Shared {
            config_path,
            fixed: Fixed {
                schedule: config.schedule,
                destination: config.destination,
                emit_scan_outcomes: config.emit_scan_outcomes,
            },
            state: Mutex::new(State {
                slots: config.scans.into_iter().map(|s| Slot::new(s, first_due)).collect(),
                retired: Vec::new(),
            }),
            reload: Mutex::new(ReloadState {
                fingerprint,
                next_check: now + RELOAD_CHECK.as_secs_f64(),
                error: None,
                restart_required: Vec::new(),
            }),
            stopping: AtomicBool::new(false),
            wake: (Mutex::new(()), Condvar::new()),
            sink: Arc::new(Mutex::new(sink)),
            secrets,
            notices: Mutex::new(notices),
            pre_scan: pre_scan.into_iter().collect(),
            clock,
            runner: testing.runner.unwrap_or_else(registered_runner),
        });
        let thread = if testing.run_loop {
            let loop_shared = shared.clone();
            Some(
                std::thread::Builder::new()
                    .name("deckard-scheduler".into())
                    .spawn(move || loop_shared.run_loop())
                    .map_err(|e| ScheduleError(format!("could not start the scheduler: {e}")))?,
            )
        } else {
            None
        };
        Ok(Scheduler { shared, thread })
    }

    /// Make the source's pairs (or the one named) due now. Err when none match. A pair
    /// already running is left as it is.
    pub fn run_now(&self, source_id: &str, config_name: Option<&str>) -> Result<Vec<ScanStatus>, ScheduleError> {
        let statuses = self.shared.run_now(source_id, config_name);
        if statuses.is_empty() {
            return Err(ScheduleError(match config_name {
                Some(name) => format!("No configured source {source_id} has a config '{name}'"),
                None => format!("No configured source has id {source_id}"),
            }));
        }
        // Started now if there's room, rather than at the next tick.
        self.shared.wake();
        Ok(statuses)
    }

    /// Every pair, in config order.
    pub fn statuses(&self) -> Vec<ScanStatus> {
        let state = lock(&self.shared.state);
        let now = self.shared.clock.now();
        state.slots.iter().map(|s| self.shared.status(s, now)).collect()
    }

    /// `apply_config_now`: apply the config file now if it changed, rather than at the
    /// next check, and start what is due. Err with why when the file as it is now can't
    /// be used (the scheduler goes on with what it had).
    pub fn reload_now(&self) -> Result<(), ScheduleError> {
        self.shared.reload_if_changed();
        self.shared.tick();
        match &lock(&self.shared.reload).error {
            Some(error) => Err(ScheduleError(error.clone())),
            None => Ok(()),
        }
    }

    /// Why the config file as it is now can't be used, if it can't.
    pub fn config_error(&self) -> Option<String> {
        lock(&self.shared.reload).error.clone()
    }

    /// The sections changed in the file that take effect only after a restart.
    pub fn restart_required(&self) -> Vec<String> {
        lock(&self.shared.reload).restart_required.clone()
    }

    /// One pass of the loop's work, for a scheduler started without its loop.
    pub fn tick(&self) {
        self.shared.tick();
    }

    /// The loop's config check, for a scheduler started without its loop.
    pub fn check_config(&self) {
        self.shared.check_config();
    }

    /// Tell running scans to stop and wait up to the engine's grace period.
    pub fn shutdown(mut self) {
        self.shutdown_within(SHUTDOWN_GRACE);
    }

    /// `shutdown`, waiting at most `grace`.
    pub fn shutdown_within(&mut self, grace: Duration) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.drain(grace);
    }
}

impl Drop for Scheduler {
    /// Dropped without `shutdown`: running scans are told to stop, and not waited for.
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.wake();
    }
}

impl Shared {
    fn notify(&self, notice: Notice) {
        let _ = lock(&self.notices).send(notice);
    }

    fn wake(&self) {
        let _guard = lock(&self.wake.0);
        self.wake.1.notify_all();
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn run_loop(self: Arc<Self>) {
        while !self.stopping() {
            // One bad iteration must not end the loop, as in JobAgent's.
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.check_config();
                self.tick();
            }));
            if pass.is_err() {
                log::error!("Unexpected error in the scan loop; continuing");
            }
            let guard = lock(&self.wake.0);
            if !self.stopping() {
                let _ = self.wake.1.wait_timeout(guard, TICK);
            }
        }
    }

    fn check_config(&self) {
        if self.clock.now() < lock(&self.reload).next_check {
            return;
        }
        self.reload_if_changed();
    }

    fn reload_if_changed(&self) {
        // Held so the loop's check and `reload_now` can't both see the change and reload
        // it twice.
        let mut reload = lock(&self.reload);
        reload.next_check = self.clock.now() + RELOAD_CHECK.as_secs_f64();
        let fingerprint = config::fingerprint(&self.config_path, Some(self.secrets.as_ref()));
        if fingerprint == reload.fingerprint {
            return;
        }
        reload.fingerprint = fingerprint;
        self.reload(&mut reload);
    }

    fn reload(&self, reload: &mut ReloadState) {
        let path = self.config_path.display();
        let config = match load(&self.config_path, self.secrets.as_ref()) {
            Ok(Some(config)) => config,
            Ok(None) => {
                let message = format!("Discovery config {path} says enabled: false, which takes effect when the engine restarts");
                log::warn!("{message}");
                reload.error = Some(message.clone());
                self.notify(Notice::ConfigRejected(message));
                return;
            }
            Err(e) => {
                log::error!("{e}\nStill scanning with the config loaded before.");
                reload.error = Some(e.clone());
                self.notify(Notice::ConfigRejected(e));
                return;
            }
        };
        let restart: Vec<String> = RESTART_ONLY
            .iter()
            .filter(|name| match **name {
                "schedule" => config.schedule != self.fixed.schedule,
                "destination" => config.destination != self.fixed.destination,
                _ => config.emit_scan_outcomes != self.fixed.emit_scan_outcomes,
            })
            .map(|s| s.to_string())
            .collect();
        if !restart.is_empty() {
            let message = format!(
                "Discovery config {path} changed {}, which take(s) effect when the engine restarts; its sources are applied now",
                restart.join(", ")
            );
            log::warn!("{message}");
            self.notify(Notice::NeedsRestart(message));
        }
        self.apply_sources(config.scans);
        reload.error = None;
        reload.restart_required = restart;
        self.notify(Notice::ConfigApplied);
    }

    fn apply_sources(&self, scans: Vec<Scan>) {
        let (mut added, mut changed) = (Vec::new(), Vec::new());
        let gone: Vec<String>;
        {
            let mut state = lock(&self.state);
            let now = self.clock.now();
            let mut old: BTreeMap<String, Slot> =
                std::mem::take(&mut state.slots).into_iter().map(|s| (s.scan.config_id.clone(), s)).collect();
            let mut slots = Vec::new();
            for scan in scans {
                let name = format!("{}/{}", scan.source_name, scan.config_name);
                let slot = match old.remove(&scan.config_id) {
                    None => {
                        added.push(name);
                        Slot::new(scan, now)
                    }
                    Some(mut slot) => {
                        if slot.scan != scan {
                            slot.scan = scan;
                            if !slot.alive() {
                                slot.next_due = slot.next_due.min(now);
                            }
                            changed.push(name);
                        }
                        slot
                    }
                };
                slots.push(slot);
            }
            gone = old.values().map(Slot::name).collect();
            for slot in old.into_values() {
                if slot.alive() {
                    slot.stop.store(true, Ordering::SeqCst);
                    state.retired.push(slot);
                }
            }
            state.slots = slots;
        }
        let path = self.config_path.display();
        let parts: Vec<String> = [("added", added), ("changed", changed), ("removed", gone)]
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(label, names)| format!("{label} {}", names.join(", ")))
            .collect();
        if parts.is_empty() {
            log::info!("Reloaded {path}: no source changed");
        } else {
            log::info!("Reloaded {path}: {}", parts.join("; "));
        }
    }

    /// Time out overdue scans, then start every due scan there is room for, most overdue
    /// first. A pair whose last run is still alive, timed out or not, is never started
    /// again alongside it.
    fn tick(self: &Arc<Self>) {
        let mut state = lock(&self.state);
        let now = self.clock.now();
        state.retired.retain(Slot::alive);
        let timeout = self.fixed.schedule.scan_timeout;
        let State { slots, retired } = &mut *state;
        for slot in slots.iter_mut().chain(retired.iter_mut()) {
            if slot.running() && now >= slot.deadline {
                slot.timed_out = true;
                slot.stop.store(true, Ordering::SeqCst);
                log::error!(
                    "Scan of '{}' has run longer than scan_timeout ({}). It has been told to stop and no longer holds a \
                     slot; it is not started again until it ends.",
                    slot.name(),
                    config::timedelta(timeout)
                );
            }
        }
        if self.stopping() {
            return;
        }
        let running = slots.iter().chain(retired.iter()).filter(|s| s.running()).count();
        let room = self.fixed.schedule.max_concurrent_scans.saturating_sub(running);
        // A pair added back before it has ended waits for it: the same pair never runs
        // twice at once.
        let ending: Vec<String> = retired.iter().map(|s| s.scan.config_id.clone()).collect();
        let mut due: Vec<usize> = (0..slots.len())
            .filter(|&i| {
                let s = &slots[i];
                !s.alive() && s.next_due <= now && !ending.contains(&s.scan.config_id)
            })
            .collect();
        due.sort_by(|&a, &b| slots[a].next_due.total_cmp(&slots[b].next_due));
        for i in due.into_iter().take(room) {
            let slot = &mut slots[i];
            slot.next_due = now + self.fixed.schedule.interval.as_secs_f64();
            slot.deadline = now + timeout.as_secs_f64();
            slot.stop = Arc::new(AtomicBool::new(false));
            slot.timed_out = false;
            slot.started_at = Some(self.clock.wall());
            let done = Arc::new(AtomicBool::new(false));
            let shared = self.clone();
            let (scan, stop, outcome, finished) = (slot.scan.clone(), slot.stop.clone(), slot.last_outcome.clone(), done.clone());
            self.notify(Notice::ScanStarted(ScanKey::of(&scan)));
            let spawned = std::thread::Builder::new()
                .name(format!("scan:{}", slot.name()))
                .spawn(move || shared.run_slot(scan, stop, outcome, finished));
            match spawned {
                Ok(thread) => slot.run = Some(Run { done, thread }),
                Err(e) => log::error!("could not start a thread for '{}': {e}", slot.name()),
            }
        }
    }

    /// One run, on its own thread: the vendor's pre-scan hook, then the connector.
    fn run_slot(&self, scan: Scan, stop: Arc<AtomicBool>, outcome: Arc<Mutex<Option<Event>>>, done: Arc<AtomicBool>) {
        struct Done(Arc<AtomicBool>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _done = Done(done);
        let key = ScanKey::of(&scan);
        let emit = self.fixed.emit_scan_outcomes;
        let mut sink = SharedSink(self.sink.clone());
        let should_stop = || self.stopping() || stop.load(Ordering::SeqCst);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(hook) = self.pre_scan.get(&scan.vendor)
                && let Err(message) = hook(&key) {
                    let publisher = scan::start(&scan, &mut sink);
                    return scan::finish(publisher, Err(ScanError::other("PreScanError", message)), emit);
                }
            (self.runner)(&scan, &mut sink, emit, &should_stop)
        }));
        match payload {
            Ok(payload) => {
                let event = scan::outcome_event(&scan, &payload);
                *lock(&outcome) = Some(event.clone());
                self.notify(Notice::ScanFinished(key, event));
            }
            // The runner never panics; this guards one that does, so the end is logged.
            Err(_) => log::error!("Scan of '{}/{}' ended with an unexpected error", scan.source_name, scan.config_name),
        }
    }

    fn run_now(&self, source_id: &str, config_name: Option<&str>) -> Vec<ScanStatus> {
        let mut state = lock(&self.state);
        let now = self.clock.now();
        let mut statuses = Vec::new();
        for slot in state.slots.iter_mut() {
            if slot.scan.source_id != source_id || config_name.is_some_and(|n| n != slot.scan.config_name) {
                continue;
            }
            if !slot.alive() {
                slot.next_due = slot.next_due.min(now);
            }
            let status = self.status(slot, now);
            match status.state {
                ScanState::Due => log::info!("Scan of '{}' asked for; it starts when a slot is free", slot.name()),
                _ => log::info!(
                    "Scan of '{}' asked for, but it is already {}",
                    slot.name(),
                    if status.stopping { "stopping" } else { "running" }
                ),
            }
            statuses.push(status);
        }
        statuses
    }

    fn status(&self, slot: &Slot, now: f64) -> ScanStatus {
        let state = if slot.alive() {
            ScanState::Running { started_at: slot.started_at.unwrap_or_else(|| self.clock.wall()) }
        } else if slot.next_due <= now {
            ScanState::Due
        } else {
            let wait = chrono::Duration::milliseconds(((slot.next_due - now).max(0.0) * 1000.0) as i64);
            ScanState::Waiting { next_at: self.clock.wall() + wait }
        };
        ScanStatus {
            key: ScanKey::of(&slot.scan),
            source_name: slot.scan.source_name.clone(),
            vendor: slot.scan.vendor.clone(),
            state,
            last_outcome: lock(&slot.last_outcome).clone(),
            stopping: slot.alive() && slot.timed_out,
            last_started_at: slot.started_at,
        }
    }

    /// `_drain`: wait for running scans up to `grace`, then name any left behind.
    fn drain(&self, grace: Duration) {
        let deadline = Instant::now() + grace;
        let alive = |state: &State| -> Vec<String> {
            state.slots.iter().chain(state.retired.iter()).filter(|s| s.alive()).map(Slot::name).collect()
        };
        loop {
            let left = alive(&lock(&self.state));
            if left.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                log::warn!(
                    "Shutting down with scan(s) still running: {}. What they delivered so far stays delivered; their \
                     outcomes are not reported.",
                    left.join(", ")
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Every run has ended: reap the threads.
        let mut state = lock(&self.state);
        let State { slots, retired } = &mut *state;
        for slot in slots.iter_mut().chain(retired.iter_mut()) {
            if let Some(run) = slot.run.take() {
                let _ = run.thread.join();
            }
        }
        log::info!("Standalone discovery stopped.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;
    use std::sync::mpsc::{Receiver, channel};

    /// A runner whose scans run until the test lets them end, and that records each run.
    #[derive(Default)]
    struct Gate {
        release: Mutex<BTreeMap<String, bool>>,
        cv: Condvar,
        runs: Mutex<Vec<String>>,
        honour_stop: AtomicBool,
    }

    impl Gate {
        fn runner(self: &Arc<Self>) -> Runner {
            let gate = self.clone();
            Arc::new(move |scan: &Scan, sink: &mut dyn Sink, emit: bool, stop: registry::StopCheck<'_>| {
                let name = format!("{}/{}", scan.source_name, scan.config_name);
                lock(&gate.runs).push(name.clone());
                let mut released = lock(&gate.release);
                loop {
                    if released.remove(&name).is_some() {
                        break;
                    }
                    if gate.honour_stop.load(Ordering::SeqCst) && stop() {
                        break;
                    }
                    released = gate.cv.wait_timeout(released, Duration::from_millis(5)).unwrap().0;
                }
                drop(released);
                let mut publisher = scan::start(scan, sink);
                publisher.stop_when(stop);
                let _ = publisher.should_stop();
                scan::finish(publisher, Ok(()), emit)
            })
        }

        fn release(&self, name: &str) {
            lock(&self.release).insert(name.into(), true);
            self.cv.notify_all();
        }

        fn runs(&self) -> Vec<String> {
            lock(&self.runs).clone()
        }
    }

    struct Collect(Arc<Mutex<Vec<Event>>>);
    impl Sink for Collect {
        fn publish(&mut self, events: &[Event]) -> Result<(), SinkError> {
            lock(&self.0).extend_from_slice(events);
            Ok(())
        }
    }

    fn source(name: &str, configs: &[&str]) -> String {
        let configs: Vec<String> = configs
            .iter()
            .map(|c| format!("{{name: {c}, query: '', query_language: none, lookback_window_seconds: 3600}}"))
            .collect();
        format!(
            "  - name: {name}\n    vendor: local\n    fields: [{{key: inventory_dir, value: /x}}]\n    configs: [{}]\n",
            configs.join(", ")
        )
    }

    fn config(schedule: &str, sources: &[String]) -> String {
        format!("version: 1\nschedule: {schedule}\nsources:\n{}", sources.concat())
    }

    struct Harness {
        scheduler: Scheduler,
        clock: Arc<ManualClock>,
        gate: Arc<Gate>,
        notices: Receiver<Notice>,
        path: PathBuf,
        events: Arc<Mutex<Vec<Event>>>,
    }

    fn harness(text: &str, pre_scan: Vec<(String, PreScan)>) -> Harness {
        registry::register_for_tests();
        let dir = crate::config::tests::tempdir();
        let path = dir.join("discovery.yaml");
        std::fs::write(&path, text).unwrap();
        let clock = Arc::new(ManualClock::default());
        let gate = Arc::new(Gate::default());
        let (tx, notices) = channel();
        let events = Arc::new(Mutex::new(Vec::new()));
        let scheduler = Scheduler::start_with(
            Options {
                config_path: path.clone(),
                sink: Box::new(Collect(events.clone())),
                secrets: Arc::new(MemorySecrets::default()),
                notices: tx,
                pre_scan,
            },
            Testing { clock: clock.clone(), runner: Some(gate.runner()), run_loop: false },
        )
        .unwrap();
        Harness { scheduler, clock, gate, notices, path, events }
    }

    /// Wait for the named runs to have started (they start on their own threads).
    fn wait_runs(h: &Harness, n: usize) -> Vec<String> {
        for _ in 0..500 {
            let runs = h.gate.runs();
            if runs.len() >= n {
                return runs;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        h.gate.runs()
    }

    fn wait_idle(h: &Harness) {
        for _ in 0..500 {
            if h.scheduler.statuses().iter().all(|s| !matches!(s.state, ScanState::Running { .. })) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("still running");
    }

    fn state(h: &Harness, i: usize) -> ScanState {
        h.scheduler.statuses()[i].state.clone()
    }

    #[test]
    fn runs_on_start_then_once_an_interval_never_doubled() {
        let h = harness(&config("{interval: 10m, max_concurrent_scans: 2}", &[source("a", &["c"])]), vec![]);
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 1), ["a/c"]);
        // Due again while still running: not started twice.
        h.clock.advance(601.0);
        h.scheduler.tick();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(h.gate.runs().len(), 1);
        // Ends; it was due 1s ago (one interval after it started), so the next tick runs it.
        h.gate.release("a/c");
        wait_idle(&h);
        assert!(matches!(state(&h, 0), ScanState::Due));
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 2).len(), 2);
        h.gate.release("a/c");
        wait_idle(&h);
        // Next due one interval after that run started.
        h.clock.advance(599.0);
        h.scheduler.tick();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(h.gate.runs().len(), 2);
        let ScanState::Waiting { .. } = state(&h, 0) else { panic!("{:?}", state(&h, 0)) };
        // The outcome event is kept and announced.
        let outcome = h.scheduler.statuses()[0].last_outcome.clone().unwrap();
        assert_eq!(outcome["event_type"], crate::SCAN_OUTCOME_EVENT);
        assert!(h.notices.try_iter().any(|n| matches!(n, Notice::ScanFinished(..))));
        assert!(!lock(&h.events).is_empty());
    }

    #[test]
    fn without_run_on_start_the_first_run_is_one_interval_in() {
        let h = harness(&config("{interval: 1h, run_on_start: false}", &[source("a", &["c"])]), vec![]);
        h.scheduler.tick();
        h.clock.advance(3599.0);
        h.scheduler.tick();
        std::thread::sleep(Duration::from_millis(20));
        assert!(h.gate.runs().is_empty());
        h.clock.advance(1.0);
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 1), ["a/c"]);
        h.gate.release("a/c");
    }

    #[test]
    fn capacity_is_shared_most_overdue_first() {
        let h = harness(
            &config("{interval: 1h, max_concurrent_scans: 1}", &[source("a", &["c"]), source("b", &["c"])]),
            vec![],
        );
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 1), ["a/c"]);
        assert!(matches!(state(&h, 1), ScanState::Due));
        h.gate.release("a/c");
        wait_idle(&h);
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 2), ["a/c", "b/c"]);
        h.gate.release("b/c");
    }

    #[test]
    fn a_run_past_scan_timeout_is_told_to_stop_and_gives_up_its_slot() {
        let h = harness(
            &config("{interval: 1h, scan_timeout: 2m, max_concurrent_scans: 1}", &[source("a", &["c"]), source("b", &["c"])]),
            vec![],
        );
        h.scheduler.tick();
        wait_runs(&h, 1);
        h.clock.advance(120.0);
        h.scheduler.tick();
        // a is stopping (it ignores the stop), b took the slot.
        assert_eq!(wait_runs(&h, 2), ["a/c", "b/c"]);
        let a = &h.scheduler.statuses()[0];
        assert!(a.stopping && matches!(a.state, ScanState::Running { .. }));
        // a is due again an hour after it started, but is not restarted while alive.
        h.gate.release("b/c");
        for _ in 0..500 {
            if !matches!(state(&h, 1), ScanState::Running { .. }) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        h.clock.advance(3600.0);
        h.scheduler.tick();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(h.gate.runs(), ["a/c", "b/c", "b/c"]);
        h.gate.release("a/c");
        h.gate.release("b/c");
    }

    #[test]
    fn run_now_makes_a_pair_due_and_leaves_a_running_one() {
        let h = harness(&config("{interval: 1h, max_concurrent_scans: 2}", &[source("a", &["c", "d"])]), vec![]);
        let id = h.scheduler.statuses()[0].key.source_id.clone();
        h.scheduler.tick();
        wait_runs(&h, 2);
        h.gate.release("a/c");
        h.gate.release("a/d");
        wait_idle(&h);
        assert!(matches!(state(&h, 0), ScanState::Waiting { .. }));
        let statuses = h.scheduler.run_now(&id, Some("c")).unwrap();
        assert_eq!(statuses.len(), 1);
        assert!(matches!(statuses[0].state, ScanState::Due));
        assert!(matches!(state(&h, 1), ScanState::Waiting { .. }));
        h.scheduler.tick();
        assert_eq!(wait_runs(&h, 3)[2], "a/c");
        let statuses = h.scheduler.run_now(&id, None).unwrap();
        assert!(matches!(statuses[0].state, ScanState::Running { .. }));
        assert!(h.scheduler.run_now("nope", None).is_err());
        h.gate.release("a/c");
        h.gate.release("a/d");
    }

    #[test]
    fn a_reload_adds_changes_and_removes_and_reports_restart_only_sections() {
        let h = harness(&config("{interval: 1h, max_concurrent_scans: 3}", &[source("a", &["c"]), source("b", &["c"])]), vec![]);
        h.gate.honour_stop.store(true, Ordering::SeqCst);
        h.scheduler.tick();
        wait_runs(&h, 2);
        h.gate.release("b/c");
        // a keeps running. Change a (running: not made due again), remove b... no: remove
        // a, add c, and change the interval.
        std::fs::write(&h.path, config("{interval: 2h, max_concurrent_scans: 3}", &[source("b", &["c", "e"]), source("c", &["c"])]))
            .unwrap();
        // Not looked at until the check is due.
        h.scheduler.check_config();
        assert_eq!(h.scheduler.statuses().len(), 2);
        h.clock.advance(5.0);
        h.scheduler.check_config();
        let names: Vec<String> =
            h.scheduler.statuses().iter().map(|s| format!("{}/{}", s.source_name, s.key.config_name)).collect();
        assert_eq!(names, ["b/c", "b/e", "c/c"]);
        let notices: Vec<Notice> = h.notices.try_iter().collect();
        assert!(notices.iter().any(|n| matches!(n, Notice::NeedsRestart(m) if m.contains("changed schedule"))));
        assert!(notices.iter().any(|n| matches!(n, Notice::ConfigApplied)));
        // a was told to stop; b/c is unchanged (waiting), b/e and c/c are due now.
        wait_idle(&h);
        assert!(matches!(state(&h, 0), ScanState::Waiting { .. }));
        h.scheduler.tick();
        let mut runs = wait_runs(&h, 4);
        runs.sort();
        assert_eq!(runs, ["a/c", "b/c", "b/e", "c/c"]);
        assert_eq!(h.scheduler.restart_required(), ["schedule"]);
        h.gate.release("b/e");
        h.gate.release("c/c");
    }

    #[test]
    fn an_unusable_file_is_reported_and_scanning_goes_on() {
        let h = harness(&config("{interval: 1h}", &[source("a", &["c"])]), vec![]);
        std::fs::write(&h.path, "version: 1\nschedule: {interval: 1h}\nsources: [{name: a}]\n").unwrap();
        let err = h.scheduler.reload_now().unwrap_err().0;
        assert!(err.contains("sources.0.vendor: Field required"), "{err}");
        assert!(h.notices.try_iter().any(|n| matches!(n, Notice::ConfigRejected(_))));
        assert_eq!(h.scheduler.statuses().len(), 1);
        assert_eq!(wait_runs(&h, 1), ["a/c"]);
        h.gate.release("a/c");
    }

    #[test]
    fn a_pre_scan_hook_runs_first_and_its_error_fails_the_scan() {
        let calls = Arc::new(Mutex::new(0));
        let counted = calls.clone();
        let hook: PreScan = Arc::new(move |_key: &ScanKey| {
            *lock(&counted) += 1;
            Err("the scanner could not run".into())
        });
        let h = harness(&config("{interval: 1h}", &[source("a", &["c"])]), vec![("local".into(), hook)]);
        h.scheduler.tick();
        wait_idle(&h);
        for _ in 0..100 {
            if h.scheduler.statuses()[0].last_outcome.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(h.gate.runs().is_empty());
        assert_eq!(*lock(&calls), 1);
        let outcome = h.scheduler.statuses()[0].last_outcome.clone().unwrap();
        assert_eq!(outcome["outcome"]["error"], "PreScanError: the scanner could not run");
        assert_eq!(outcome["outcome"]["succeeded"], false);
    }

    #[test]
    fn shutdown_stops_running_scans_within_the_grace_period() {
        let mut h = harness(&config("{interval: 1h}", &[source("a", &["c"])]), vec![]);
        h.gate.honour_stop.store(true, Ordering::SeqCst);
        h.scheduler.tick();
        wait_runs(&h, 1);
        let started = Instant::now();
        h.scheduler.shutdown_within(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(2));
        // Told to stop, the run reports itself cancelled.
        let finished: Vec<Event> = lock(&h.events).clone();
        let outcome = finished.iter().find(|e| e["event_type"] == crate::SCAN_OUTCOME_EVENT).unwrap();
        assert_eq!(outcome["outcome"]["error_code"], "cancelled");
    }

    #[test]
    fn start_refuses_an_unusable_config() {
        registry::register_for_tests();
        let dir = crate::config::tests::tempdir();
        let path = dir.join("discovery.yaml");
        std::fs::write(&path, "version: 2\n").unwrap();
        let (tx, _rx) = channel();
        let err = Scheduler::start(Options {
            config_path: path,
            sink: Box::new(Collect(Default::default())),
            secrets: Arc::new(MemorySecrets::default()),
            notices: tx,
            pre_scan: vec![],
        })
        .err()
        .unwrap();
        assert!(err.0.contains("version: Input should be 1"), "{}", err.0);
    }
}
