//! The daemon's side of lineage (plan 13): a thread that feeds the local store
//! off the hook path, and the questions asked of it.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mcli_contracts::{HealthReport, HealthStatus, TelemetryEnvelope};
use mcli_core::{ErrorCode, McliError, McliHome};
use mcli_lineage::{trace, LineageGraph, Local, ProvStore, Ref};
use mcli_telemetry::{LocalFacts, Tap};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// What lineage does not claim. It goes with every answer.
pub const NOTE: &str = "records the actions mcli observed; it is not proof of compliance, \
                        and the local store can be edited by its user";

/// Names the shape of a lineage export.
pub const EXPORT_SCHEMA: &str = "mcli.lineage.export/v1";

/// Records that may wait for the store.
const QUEUE: usize = 1024;
/// How often losses are written down when nothing else happens.
const TICK: Duration = Duration::from_millis(500);
/// How long records are kept unless `lineage.retention_days` says otherwise.
pub const DEFAULT_RETENTION_DAYS: u32 = 90;
/// How often old records are looked for.
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How long stopping waits for the queue.
const DRAIN_WAIT: Duration = Duration::from_secs(1);
const DRAIN_PATIENTLY: Duration = Duration::from_secs(20);
/// Files of one commit that are recorded; the rest are counted as lost.
pub const MAX_COMMIT_FILES: usize = 1024;

/// In a directory of its own, which the store tightens to 0700.
pub fn store_path(home: &McliHome) -> PathBuf {
    home.root().join("lineage/lineage.db")
}

/// Losses the store itself could not be told of: one byte each.
fn missed_path(home: &McliHome) -> PathBuf {
    home.root().join("lineage.missed")
}

/// Count records that never reached the store, without needing the store.
pub fn note_missed(home: &McliHome, n: u64) {
    let written = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(missed_path(home))
        .and_then(|mut f| f.write_all(&vec![b'.'; n.min(4096) as usize]));
    if let Err(e) = written {
        tracing::warn!(error = %e, "lost lineage records could not be counted");
    }
}

pub fn missed(home: &McliHome) -> u64 {
    std::fs::metadata(missed_path(home)).map_or(0, |m| m.len())
}

enum Message {
    Record(Box<TelemetryEnvelope>, LocalFacts),
    Graph(Vec<Value>),
    Flush(mpsc::Sender<()>),
}

#[derive(Default)]
struct Counts {
    records: AtomicU64,
    /// Every record lost since the daemon started.
    missed: AtomicU64,
    /// Losses not yet written down.
    unsaved: AtomicU64,
    losing: AtomicBool,
}

impl Counts {
    fn lost(&self, n: u64) {
        self.missed.fetch_add(n, Ordering::Relaxed);
        self.unsaved.fetch_add(n, Ordering::Relaxed);
        self.losing.store(true, Ordering::Relaxed);
    }
}

/// The lineage side of the recorder. Nothing here blocks the caller.
pub struct Feed {
    queue: SyncSender<Message>,
    counts: Arc<Counts>,
    retention: Arc<AtomicU32>,
}

struct Writer {
    home: McliHome,
    counts: Arc<Counts>,
    retention: Arc<AtomicU32>,
    store: Option<ProvStore>,
}

impl Writer {
    /// Opens on first use and again after a failure.
    fn store(&mut self) -> Option<&mut ProvStore> {
        if self.store.is_none() {
            self.store = ProvStore::open(&store_path(&self.home))
                .map_err(|e| tracing::warn!(error = %e, "cannot open the lineage store"))
                .ok();
        }
        self.store.as_mut()
    }

    /// A refused or unwritable record is counted, never passed on.
    fn insert(&mut self, graph: &[Value], paths: LocalFacts) {
        let at = SystemTime::now();
        let done = match self.store() {
            None => false,
            Some(store) => {
                let mut local = Local {
                    paths: paths.paths,
                    commit: None,
                    recorded_at: at,
                };
                // Paths the store would refuse must not cost the record.
                local.paths.retain(|(_, p)| p.len() <= 4096);
                let mut result = store.insert(graph, &local);
                local.paths.clear();
                for commit in paths.commits {
                    local.commit = Some(commit);
                    result = result.and_then(|()| store.insert(&[], &local));
                }
                result
                    .map_err(|e| tracing::warn!(error = %e, "a lineage record was not stored"))
                    .is_ok()
            }
        };
        if done {
            self.counts.records.fetch_add(1, Ordering::Relaxed);
            self.counts.losing.store(false, Ordering::Relaxed);
        } else {
            // A broken connection is replaced next time.
            self.store = None;
            self.counts.lost(1);
        }
    }

    /// Tell the store of its losses, or note them beside it.
    fn save_losses(&mut self) {
        let n = self.counts.unsaved.swap(0, Ordering::Relaxed);
        if n == 0 {
            return;
        }
        let told = self.store().is_some_and(|s| s.note_gap(n).is_ok());
        if !told {
            note_missed(&self.home, n);
        }
    }

    /// Drop records older than the retention. What goes is counted in the store,
    /// so an answer can say it may be missing something.
    fn prune(&mut self) {
        let days = self.retention.load(Ordering::Relaxed);
        if days == 0 {
            return;
        }
        let keep = Duration::from_secs(u64::from(days) * 86_400);
        let Some(cutoff) = SystemTime::now().checked_sub(keep) else {
            return;
        };
        let Some(store) = self.store() else { return };
        match store.prune(cutoff) {
            Ok(done) if done.nodes > 0 => {
                tracing::info!(nodes = done.nodes, edges = done.edges, "old lineage pruned");
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(error = %e, "lineage could not be pruned");
                self.store = None;
            }
        }
    }

    fn run(mut self, queue: Receiver<Message>) {
        let mut pruned: Option<Instant> = None;
        loop {
            if pruned.is_none_or(|at| at.elapsed() >= PRUNE_EVERY) {
                self.prune();
                pruned = Some(Instant::now());
            }
            match queue.recv_timeout(TICK) {
                Ok(Message::Record(envelope, local)) => {
                    self.insert(&envelope.provenance.graph, local);
                }
                Ok(Message::Graph(graph)) => self.insert(&graph, LocalFacts::default()),
                Ok(Message::Flush(done)) => {
                    self.save_losses();
                    let _ = done.send(());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.save_losses();
        }
        self.save_losses();
    }
}

impl Feed {
    /// Never fails: trouble shows in [`Tap::health`]. `retention_days` holds
    /// from the first prune, which is at once; see [`Self::set_retention`].
    pub fn start(home: &McliHome, retention_days: u32) -> Arc<Self> {
        let (queue, messages) = mpsc::sync_channel(QUEUE);
        let counts = Arc::new(Counts::default());
        let retention = Arc::new(AtomicU32::new(retention_days));
        let writer = Writer {
            home: home.clone(),
            counts: counts.clone(),
            retention: retention.clone(),
            store: None,
        };
        let spawned = thread::Builder::new()
            .name("mcli-lineage".into())
            .spawn(move || writer.run(messages));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no lineage writer");
        }
        Arc::new(Self {
            queue,
            counts,
            retention,
        })
    }

    /// Days to keep records; 0 keeps them for ever.
    pub fn set_retention(&self, days: u32) {
        self.retention.store(days, Ordering::Relaxed);
    }

    fn send(&self, message: Message) {
        if self.queue.try_send(message).is_err() {
            self.counts.lost(1);
        }
    }

    /// Record a graph that is not an event: what a loaded pack ships.
    pub fn graph(&self, graph: Vec<Value>) {
        self.send(Message::Graph(graph));
    }

    /// Wait, briefly, for what has been queued: at shutdown, which must not hang.
    pub fn drain_briefly(&self) {
        self.drain_for(DRAIN_WAIT);
    }

    /// Wait for what has been queued, as long as a slow disk may need to open the
    /// store. Returns at once when it is done.
    pub fn drain(&self) {
        self.drain_for(DRAIN_PATIENTLY);
    }

    fn drain_for(&self, wait: Duration) {
        let (done, ack) = mpsc::channel();
        if self.queue.try_send(Message::Flush(done)).is_ok() {
            let _ = ack.recv_timeout(wait);
        }
    }
}

impl Tap for Feed {
    fn record(&self, envelope: &TelemetryEnvelope, local: LocalFacts) {
        self.send(Message::Record(Box::new(envelope.clone()), local));
    }

    fn lost(&self, n: u64) {
        self.counts.lost(n);
    }

    fn losing(&self) -> bool {
        self.counts.losing.load(Ordering::Relaxed)
    }

    fn health(&self) -> HealthReport {
        let losing = self.losing();
        let counters: BTreeMap<String, u64> = [
            ("records_total", &self.counts.records),
            ("missed_total", &self.counts.missed),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.load(Ordering::Relaxed)))
        .collect();
        HealthReport {
            component_id: "lineage".into(),
            interface_id: Some("IF-05".into()),
            status: if losing {
                HealthStatus::Degraded
            } else {
                HealthStatus::Healthy
            },
            reason: losing.then(|| "records are not being stored".into()),
            since: "1970-01-01T00:00:00Z".into(),
            counters,
            detail: Default::default(),
        }
    }
}

/// A file a commit added or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitFile {
    pub path: String,
    pub blob: String,
    /// The blob it replaced.
    pub from: Option<String>,
}

/// What the `post-commit` shim reports. It stays on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecord {
    pub workspace_root: String,
    pub commit: String,
    pub files: Vec<CommitFile>,
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_object_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && is_hex(s)
}

fn valid(workspace_root: &str, files: &[CommitFile]) -> bool {
    let file = |f: &CommitFile| {
        !f.path.is_empty()
            && f.path.len() <= 4096
            && is_object_id(&f.blob)
            && f.from.as_deref().is_none_or(is_object_id)
    };
    workspace_root.starts_with('/') && files.len() <= MAX_COMMIT_FILES && files.iter().all(file)
}

impl CommitRecord {
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(body).ok()?;
        (is_object_id(&record.commit) && valid(&record.workspace_root, &record.files))
            .then_some(record)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpEvent {
    Invoked,
    Withheld,
}

/// What `mcli mcp serve` reports of a proxied tool. There is no field for
/// arguments or results, and an unknown one is refused (G5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpRecord {
    pub workspace_root: String,
    /// The assistant that asked.
    pub surface: String,
    pub event: McpEvent,
    pub server: String,
    pub tool: String,
}

impl McpRecord {
    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(body).ok()?;
        (record.surface.len() <= 64
            && record.server.len() <= 200
            && record.tool.len() <= 128
            && record.workspace_root.len() <= 4096
            && valid(&record.workspace_root, &[]))
        .then_some(record)
    }
}

/// A pattern that was injected, as `mcli pattern inject` or the daemon itself
/// reports it. Paths and ids only: no content, no parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InjectionRecord {
    pub workspace_root: String,
    /// `cli`, or the assistant that asked.
    pub surface: String,
    pub pattern_id: String,
    pub concepts: Vec<String>,
    pub lock_digest: String,
    pub files: Vec<CommitFile>,
}

impl InjectionRecord {
    /// What `applied` did.
    pub fn new(plan: &mcli_inject::Plan, applied: &mcli_inject::Applied, surface: &str) -> Self {
        let file = |f: &mcli_inject::WrittenFile| CommitFile {
            path: f.path.clone(),
            blob: f.blob.clone(),
            from: f.from.clone(),
        };
        Self {
            workspace_root: plan.root.to_string_lossy().into_owned(),
            surface: surface.into(),
            pattern_id: plan.pattern_id.clone(),
            concepts: plan.concepts.clone(),
            lock_digest: applied.lock_digest.clone(),
            files: applied.written.iter().map(file).collect(),
        }
    }

    /// Parses a report from a local caller, which is not trusted to be honest:
    /// anything outside the shape `new` produces is refused, so the store never
    /// keeps a forged record as provenance.
    pub fn parse(body: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(body).ok()?;
        let ok = record.surface.len() <= 64
            && record.pattern_id.len() <= 200
            && valid_digest(&record.lock_digest)
            && valid_concepts(&record.concepts)
            && valid(&record.workspace_root, &record.files)
            && record.files.iter().all(|f| valid_relative_path(&f.path));
        ok.then_some(record)
    }
}

/// `sha256:` and 64 lowercase hex digits, as `apply` writes it.
fn valid_digest(d: &str) -> bool {
    d.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// The concept pattern of `contracts/schemas/mcli-pack.schema.json`:
/// `^[a-z][a-z0-9.]*:[a-z0-9][a-z0-9_.-]*$`, at most 96 bytes, at most 32
/// items, no repeats.
fn valid_concepts(concepts: &[String]) -> bool {
    fn concept(c: &str) -> bool {
        let Some((ns, name)) = c.split_once(':') else {
            return false;
        };
        c.len() <= 96
            && ns.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && ns
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
            && name
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && name.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
            })
    }
    let unique: std::collections::HashSet<&String> = concepts.iter().collect();
    concepts.len() <= 32 && unique.len() == concepts.len() && concepts.iter().all(|c| concept(c))
}

/// Relative to the workspace root: non-empty, no NUL, and no empty, `.` or
/// `..` component (so no absolute paths and no escape from the root).
fn valid_relative_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\0')
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// An answer: the graph, and the local paths of its files.
pub struct Report {
    pub graph: LineageGraph,
    /// Entity to the paths it had. Never part of an export.
    pub paths: BTreeMap<String, Vec<String>>,
}

impl Report {
    /// The shareable answer: ids and keyed hashes only. Its own schema, not the
    /// IF-05 envelope: `graph` is PROV-O JSON-LD.
    pub fn export(&self) -> Value {
        json!({
            "schema": EXPORT_SCHEMA,
            "found": self.graph.found,
            "graph": self.graph.to_jsonld(),
            "gaps": self.graph.gaps,
            "note": NOTE,
        })
    }
}

fn failed(e: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, e.to_string())
}

/// The store, unless nothing was ever recorded.
pub fn open_existing(home: &McliHome) -> Result<Option<ProvStore>, McliError> {
    let path = store_path(home);
    match path.symlink_metadata() {
        Ok(_) => ProvStore::open(&path).map(Some).map_err(failed),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(format!("{}: {e}", path.display()))),
    }
}

/// Trace `r` in the store of `home`.
pub fn query(home: &McliHome, r: &Ref) -> Result<Report, McliError> {
    let mut report = Report {
        graph: LineageGraph {
            found: false,
            nodes: Vec::new(),
            gaps: Vec::new(),
        },
        paths: BTreeMap::new(),
    };
    if let Some(store) = open_existing(home)? {
        report.graph = trace(&store, r).map_err(failed)?;
        for node in &report.graph.nodes {
            let paths = store.paths_of(&node.id).map_err(failed)?;
            if !paths.is_empty() {
                report.paths.insert(node.id.clone(), paths);
            }
        }
    }
    let lost = missed(home);
    if lost > 0 {
        let gap = format!("{lost} records never reached the lineage store");
        report.graph.gaps.push(gap);
    }
    Ok(report)
}

/// The entity of the blob `id`, if this machine has a key to name it with.
pub fn entity(home: &McliHome, id: &str) -> Result<Option<String>, McliError> {
    Ok(mcli_telemetry::local_keys(home)?.map(|keys| keys.file_iri(id)))
}

/// `GET /v1/lineage/{ref}`: an entity id, a commit id or a git blob id. Paths
/// are not taken: they would travel in URLs. `None` if it is none of those.
pub(crate) fn lookup(home: &McliHome, reference: &str) -> Result<Option<Report>, McliError> {
    if reference.starts_with("urn:") {
        return query(home, &Ref::Entity(reference.into())).map(Some);
    }
    if reference.len() < 4 || reference.len() > 64 || !is_hex(reference) {
        return Ok(None);
    }
    let report = query(home, &Ref::Commit(reference.into()))?;
    if report.graph.found || !is_object_id(reference) {
        return Ok(Some(report));
    }
    match entity(home, reference)? {
        Some(iri) => query(home, &Ref::Entity(iri)).map(Some),
        None => Ok(Some(report)),
    }
}
