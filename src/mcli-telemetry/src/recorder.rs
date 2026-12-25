//! The sink: a bounded channel in front of one writer thread, so that the hook
//! path never waits for a disk.

use std::collections::{BTreeMap, HashMap};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use mcli_contracts::{HealthReport, HealthStatus};
use mcli_core::McliHome;

use crate::keys::Keys;
use crate::scrub::{local_facts, scrub, RawEvent};
use crate::wal::{self, Wal, DEFAULT_CAP_BYTES};
use crate::{Config, EventSink, Tap};

/// How long stopping waits for queued events to be written.
const DRAIN_WAIT: Duration = Duration::from_secs(1);
/// Workspaces whose git identity is remembered.
const MAX_IDENTITIES: usize = 256;

pub struct Options {
    /// Events that may wait for the writer.
    pub queue: usize,
    pub cap_bytes: u64,
    /// Caps the store's file, as a full disk would.
    pub max_pages: Option<u32>,
    /// The git identity for a workspace.
    pub identity: Box<dyn Fn(&str) -> String + Send>,
    /// Takes every envelope, whether or not the queue can hold it (plan 13).
    pub tap: Option<Arc<dyn Tap>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            queue: 1024,
            cap_bytes: DEFAULT_CAP_BYTES,
            max_pages: None,
            identity: Box::new(git_identity),
            tap: None,
        }
    }
}

/// `git config user.email` as seen from the workspace, else the user id.
fn git_identity(workspace: &str) -> String {
    Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["config", "--get", "user.email"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|email| email.trim().to_string())
        .filter(|email| !email.is_empty())
        .unwrap_or_else(|| format!("uid:{}", rustix::process::geteuid().as_raw()))
}

#[derive(Default)]
struct Shared {
    /// Drops not yet added to the stored total.
    unsaved_drops: AtomicU64,
    losing: AtomicBool,
    key_failed: AtomicBool,
    write_failed: AtomicBool,
    replaced_corrupt: AtomicBool,
}

impl Shared {
    fn dropped(&self) {
        self.unsaved_drops.fetch_add(1, Ordering::Relaxed);
        self.losing.store(true, Ordering::Relaxed);
    }
}

enum Message {
    Event(Box<RawEvent>),
    Flush(mpsc::Sender<()>),
}

pub struct Recorder {
    home: McliHome,
    queue: Option<SyncSender<Message>>,
    shared: Arc<Shared>,
    done: Mutex<Receiver<()>>,
    since: SystemTime,
    tap: Option<Arc<dyn Tap>>,
}

struct Writer {
    home: McliHome,
    options: Options,
    shared: Arc<Shared>,
    keys: Option<Keys>,
    store: Option<Wal>,
    identities: HashMap<String, String>,
}

impl Writer {
    /// Loads on first use and again after a failure.
    fn load_keys(&mut self) {
        if self.keys.is_none() {
            let keys = Keys::load_or_create(&wal::key_path(&self.home));
            self.shared
                .key_failed
                .store(keys.is_err(), Ordering::Relaxed);
            self.keys = keys
                .map_err(|e| tracing::warn!(error = %e, "telemetry is off"))
                .ok();
        }
    }

    /// Opens on first use and again after a failure; a corrupt file is moved
    /// aside and a new one started.
    fn open(&mut self) {
        self.load_keys();
        if self.store.is_none() && self.keys.is_some() {
            let path = self.home.wal_db();
            let mut opened = Wal::open(&path, self.options.max_pages);
            if opened.as_ref().is_err_and(|e| e.is_corrupt()) {
                self.set_aside();
                opened = Wal::open(&path, self.options.max_pages);
            }
            match opened {
                Ok(wal) => self.store = Some(wal),
                Err(e) => tracing::warn!(error = %e, "cannot open the telemetry store"),
            }
        }
    }

    fn set_aside(&self) {
        let path = self.home.wal_db();
        tracing::warn!("the telemetry store is corrupt; starting a new one");
        self.shared.replaced_corrupt.store(true, Ordering::Relaxed);
        if let Err(e) = std::fs::rename(&path, path.with_extension("db.corrupt")) {
            tracing::warn!(error = %e, "cannot move the corrupt store");
        }
        for side in ["db-wal", "db-shm"] {
            let _ = std::fs::remove_file(path.with_extension(side));
        }
    }

    fn record(&mut self, mut event: RawEvent) {
        if event.git_identity.is_empty() {
            if self.identities.len() >= MAX_IDENTITIES {
                self.identities.clear();
            }
            event.git_identity = self
                .identities
                .entry(event.workspace_root.clone())
                .or_insert_with_key(|root| (self.options.identity)(root))
                .clone();
        }
        let cap = self.options.cap_bytes;
        self.open();
        let Some(keys) = &self.keys else {
            self.shared.write_failed.store(true, Ordering::Relaxed);
            if let Some(tap) = &self.options.tap {
                tap.lost(1);
            }
            return self.shared.dropped();
        };
        let local = self.options.tap.as_ref().map(|_| local_facts(&event, keys));
        let envelope = scrub(event, keys);
        // Ahead of the queue: what telemetry drops, lineage keeps.
        if let (Some(tap), Some(local)) = (&self.options.tap, local) {
            tap.record(&envelope, local);
        }
        let Some(wal) = &mut self.store else {
            self.shared.write_failed.store(true, Ordering::Relaxed);
            return self.shared.dropped();
        };
        let written = wal.append(&envelope, keys, cap);
        match written {
            Ok(()) => {
                self.shared.write_failed.store(false, Ordering::Relaxed);
                self.shared.losing.store(false, Ordering::Relaxed);
                self.save_drops();
            }
            Err(e) => {
                tracing::warn!(error = %e, "an event was not stored");
                self.shared.write_failed.store(true, Ordering::Relaxed);
                self.shared.dropped();
                if e.is_corrupt() {
                    self.store = None;
                    self.set_aside();
                }
            }
        }
    }

    fn save_drops(&mut self) {
        let n = self.shared.unsaved_drops.swap(0, Ordering::Relaxed);
        let Some(wal) = self.store.as_ref().filter(|_| n > 0) else {
            self.shared.unsaved_drops.fetch_add(n, Ordering::Relaxed);
            return;
        };
        if wal.add("dropped_events_total", n).is_err() {
            self.shared.unsaved_drops.fetch_add(n, Ordering::Relaxed);
        }
    }

    fn run(mut self, queue: Receiver<Message>) {
        // Opened at once, so health is right before the first event.
        self.open();
        for message in queue {
            match message {
                Message::Event(event) => self.record(*event),
                Message::Flush(done) => {
                    self.save_drops();
                    let _ = done.send(());
                }
            }
        }
        self.save_drops();
    }
}

impl Recorder {
    /// Never fails: trouble shows in [`EventSink::health`].
    pub fn start(home: &McliHome, options: Options) -> Self {
        let tap = options.tap.clone();
        let shared = Arc::new(Shared::default());
        let (queue, events) = mpsc::sync_channel(options.queue);
        let (finished, done) = mpsc::channel::<()>();
        let writer = Writer {
            home: home.clone(),
            options,
            shared: shared.clone(),
            keys: None,
            store: None,
            identities: HashMap::new(),
        };
        let spawned = thread::Builder::new()
            .name("mcli-telemetry".into())
            .spawn(move || {
                writer.run(events);
                drop(finished);
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no telemetry writer");
        }
        Self {
            home: home.clone(),
            queue: Some(queue),
            shared,
            done: Mutex::new(done),
            since: SystemTime::now(),
            tap,
        }
    }

    /// Wait until everything emitted so far has been written or counted.
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        if let Some(queue) = &self.queue {
            if queue.send(Message::Flush(done)).is_ok() {
                let _ = wait.recv();
            }
        }
    }

    /// As `flush`, for a shutdown that must not hang.
    pub fn drain(&self) {
        let (done, wait) = mpsc::channel();
        let Some(queue) = &self.queue else { return };
        let until = std::time::Instant::now() + DRAIN_WAIT;
        let mut message = Message::Flush(done);
        while let Err(TrySendError::Full(back)) = queue.try_send(message) {
            if std::time::Instant::now() >= until {
                return;
            }
            message = back;
            thread::sleep(Duration::from_millis(10));
        }
        let _ = wait.recv_timeout(until.saturating_duration_since(std::time::Instant::now()));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.queue.take();
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = done.recv_timeout(DRAIN_WAIT);
    }
}

impl EventSink for Recorder {
    fn emit(&self, event: RawEvent) {
        let Some(queue) = &self.queue else { return };
        match queue.try_send(Message::Event(Box::new(event))) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.shared.dropped();
                if let Some(tap) = &self.tap {
                    tap.lost(1);
                }
            }
        }
    }

    fn lineage_losing(&self) -> bool {
        self.tap.as_ref().is_some_and(|tap| tap.losing())
    }

    fn reports(&self) -> Vec<HealthReport> {
        let tap = self.tap.as_ref().map(|tap| tap.health());
        std::iter::once(self.health()).chain(tap).collect()
    }

    fn losing(&self) -> bool {
        self.shared.losing.load(Ordering::Relaxed)
    }

    fn health(&self) -> HealthReport {
        let stored = wal::stats(&self.home).ok();
        let mut counters: BTreeMap<String, u64> = [
            "events_total",
            "exported_total",
            "dropped_events_total",
            "export_failures_total",
        ]
        .into_iter()
        .map(|name| {
            let value = stored.as_ref().map_or(0, |s| s.count(name));
            (name.to_string(), value)
        })
        .collect();
        *counters.entry("dropped_events_total".into()).or_default() +=
            self.shared.unsaved_drops.load(Ordering::Relaxed);
        counters.insert(
            "wal_queue_depth".into(),
            stored.as_ref().map_or(0, |s| s.queue_depth),
        );

        let flag = |f: &AtomicBool| f.load(Ordering::Relaxed);
        let mut reasons = vec!["no keychain: the key is in a 0600 file"];
        if flag(&self.shared.key_failed) {
            reasons.push("the key is unavailable");
        }
        if flag(&self.shared.write_failed) {
            reasons.push("events cannot be written");
        }
        if flag(&self.shared.replaced_corrupt) {
            reasons.push("a corrupt event store was replaced");
        }
        if self.losing() {
            reasons.push("events are being dropped");
        }
        if Config::load(&self.home).and_then(|c| c.endpoint()).is_err() {
            reasons.push("the export configuration is unusable");
        }
        HealthReport {
            component_id: "telemetry".into(),
            interface_id: Some("IF-05".into()),
            status: HealthStatus::Degraded,
            reason: Some(reasons.join("; ")),
            since: crate::scrub::rfc3339(self.since),
            counters,
            detail: Default::default(),
        }
    }
}
