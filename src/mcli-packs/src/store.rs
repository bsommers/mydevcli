//! Resolution, the blob cache, the lock and the active revision, under
//! `<home>/packs`. `state.json` is replaced in one rename, after every blob it
//! names is on disk, so a reader sees the old revision or the new one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::{decode, read_limited, Kind, Lock, LockedPack, PackClass, Pin};
use mcli_domain::policy::PolicySnapshot;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::bundle::{Bundle, EXTENSION, MAX_BUNDLE_BYTES};
use crate::compose::{merge, revision, Conflict};
use crate::config::{SourceSpec, SourcesConfig, TrustRoot};
use crate::files::atomic_write;
use crate::sign::VerifiedPack;
use crate::source::{open_source, PackRef, SourceError};
use crate::workspace::Workspace;

/// The evaluator name given to rules of a stale pack. No evaluator registers
/// it, so the host applies each rule's `on_unavailable`.
const STALE: &str = "stale";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Update {
    #[default]
    None,
    All,
    Pack(String),
}

#[derive(Debug, Clone)]
pub struct SyncOptions {
    pub lock_path: PathBuf,
    pub update: Update,
    /// Set only from the command line, never from a file.
    pub allow_downgrade: bool,
    /// `false` resolves and writes the lock only (`mcli lock`).
    pub activate: bool,
    pub now: SystemTime,
    /// Restricts the lock entries to packs that apply here.
    pub workspace: Option<Workspace>,
}

impl SyncOptions {
    pub fn new(lock_path: PathBuf, now: SystemTime) -> Self {
        Self {
            lock_path,
            update: Update::None,
            allow_downgrade: false,
            activate: true,
            now,
            workspace: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// Unreachable and nothing cached.
    Disconnected,
    Missing,
    /// Failed verification or has another signer than before.
    Rejected,
    Downgrade,
    Unsupported,
}

impl FailureKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Missing => "missing",
            Self::Rejected => "rejected",
            Self::Downgrade => "downgrade",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFailure {
    pub name: String,
    pub kind: FailureKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackChange {
    pub name: String,
    pub from: Option<String>,
    pub to: String,
}

#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    /// The lock as written.
    pub locked: Vec<LockedPack>,
    pub failures: Vec<PackFailure>,
    /// `pack:<name>:<cached|expired|failure>` and `trust:<identity>:<why>`.
    pub degraded: Vec<String>,
    /// Entries that differ from the lock or the active revision.
    pub changed: Vec<PackChange>,
    pub conflicts: Vec<Conflict>,
    /// Of every pack now resolved; `None` when there is none.
    pub revision: Option<String>,
    pub activated: bool,
}

#[derive(Debug)]
pub enum SyncError {
    Config(String),
    Io(String),
    /// The lock or the stored state cannot be read.
    State(String),
    DigestMismatch {
        pack: String,
        locked: String,
        found: String,
    },
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(why) => write!(f, "sources: {why}"),
            Self::Io(why) | Self::State(why) => f.write_str(why),
            Self::DigestMismatch {
                pack,
                locked,
                found,
            } => write!(
                f,
                "pack {pack}: the source serves {found} but {locked} is locked; \
                 if the change is expected, run `mcli lock --update {pack}`"
            ),
        }
    }
}

impl std::error::Error for SyncError {}

#[derive(Debug)]
pub enum LoadError {
    State(String),
    /// Some active packs no longer verify. `partial` holds the others; a caller
    /// with a snapshot in memory keeps it, and one without must not treat the
    /// missing rules as allowed silently.
    Rejected {
        failures: Vec<PackFailure>,
        partial: Box<Active>,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State(why) => f.write_str(why),
            Self::Rejected { failures, .. } => {
                f.write_str("active packs do not verify:")?;
                failures
                    .iter()
                    .try_for_each(|p| write!(f, " {}: {};", p.name, p.message))
            }
        }
    }
}

impl std::error::Error for LoadError {}

#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub now: SystemTime,
    /// A pack its source has not confirmed for this long is stale.
    pub max_age: Option<Duration>,
}

impl LoadOptions {
    pub fn new(now: SystemTime) -> Self {
        Self { now, max_age: None }
    }
}

/// The active revision, reverified.
#[derive(Debug, Clone)]
pub struct Active {
    packs: Vec<VerifiedPack>,
    stale: BTreeSet<String>,
    pub degraded: Vec<String>,
}

impl Active {
    pub fn packs(&self) -> &[VerifiedPack] {
        &self.packs
    }

    /// Every active pack.
    pub fn snapshot(&self) -> PolicySnapshot {
        self.snapshot_protecting(&BTreeSet::new())
    }

    /// As [`Active::snapshot`], where the rules of the packs with these digests
    /// cannot be replaced or loosened by any other pack. The caller vouches for
    /// them: see [`Store::vouched_by_system`].
    pub fn snapshot_protecting(&self, digests: &BTreeSet<String>) -> PolicySnapshot {
        let packs: Vec<_> = self.packs.iter().collect();
        self.build(&packs, digests).0
    }

    /// The packs that apply to a workspace. Security packs always do (G3).
    pub fn snapshot_for(&self, workspace: &Workspace) -> PolicySnapshot {
        let packs: Vec<_> = self
            .packs
            .iter()
            .filter(|p| applies(p, workspace))
            .collect();
        self.build(&packs, &BTreeSet::new()).0
    }

    pub fn conflicts(&self) -> Vec<Conflict> {
        let packs: Vec<_> = self.packs.iter().collect();
        self.build(&packs, &BTreeSet::new()).1
    }

    fn build(
        &self,
        packs: &[&VerifiedPack],
        protected: &BTreeSet<String>,
    ) -> (PolicySnapshot, Vec<Conflict>) {
        let (mut snapshot, conflicts, owners) = merge(packs, protected);
        let mut changed = false;
        for (id, rule) in &mut snapshot.rules {
            if self.stale.contains(&owners[id]) {
                rule.evaluator = STALE.to_string();
                changed = true;
            }
        }
        if changed {
            snapshot.revision = revision(&snapshot);
        }
        (snapshot, conflicts)
    }
}

fn applies(pack: &VerifiedPack, workspace: &Workspace) -> bool {
    pack.manifest().class == PackClass::Security
        || workspace.selects(pack.manifest().targeting.as_ref())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    name: String,
    version: String,
    digest: String,
    signer: String,
    source: String,
    constraint: String,
    pin: String,
    /// Unix seconds at which a source last served this release.
    confirmed_at: u64,
}

impl Entry {
    fn locked(&self) -> LockedPack {
        LockedPack {
            name: self.name.clone(),
            version: self.version.clone(),
            source: self.source.clone(),
            digest: self.digest.clone(),
            signer: self.signer.clone(),
            constraint: self.constraint.clone(),
            pin: match self.pin.as_str() {
                "floating" => Pin::Floating,
                _ => Pin::Exact,
            },
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct State {
    format: u32,
    /// The highest version ever activated, per pack.
    seen: BTreeMap<String, String>,
    /// `None` until the first activation.
    active: Option<Vec<Entry>>,
    /// The organisation bundle, kept apart so that no pack can stand in for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) org: Option<OrgEntry>,
    /// The highest organisation bundle version ever activated, per name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) org_seen: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrgEntry {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) digest: String,
}

/// What a pack was resolved to before: the lock entry, else the active one.
struct Base {
    version: Version,
    digest: String,
    signer: String,
}

impl Base {
    fn new(version: &str, digest: &str, signer: &str) -> Option<Self> {
        Some(Self {
            version: Version::parse(version).ok()?,
            digest: digest.to_string(),
            signer: signer.to_string(),
        })
    }
}

struct Resolved {
    pack: VerifiedPack,
    bytes: Vec<u8>,
    cached: bool,
    /// Why a floating update was passed over.
    skipped: Option<String>,
}

enum Failed {
    Pack(FailureKind, String),
    Abort(SyncError),
}

struct Context<'a> {
    store: &'a Store,
    trust: TrustRoot,
    options: &'a SyncOptions,
}

impl Context<'_> {
    /// `floor` is the highest version this pack has been at.
    fn resolve(
        &self,
        spec: &SourceSpec,
        base: Option<&Base>,
        fallback: Option<&Base>,
        floor: Option<&Version>,
    ) -> Result<Resolved, Failed> {
        let refuse_older = |v: &Version| match floor {
            Some(floor) if v < floor && !self.options.allow_downgrade => Err(Failed::Pack(
                FailureKind::Downgrade,
                format!("{v} is older than {floor}, already seen"),
            )),
            _ => Ok(()),
        };
        let constraint = VersionReq::parse(&spec.constraint)
            .map_err(|e| Failed::Abort(SyncError::Config(e.to_string())))?;
        let base = base.filter(|b| constraint.matches(&b.version));
        let cached = |why: String| {
            let Some(known) = base.or(fallback) else {
                return Err(Failed::Pack(FailureKind::Disconnected, why));
            };
            refuse_older(&known.version)?;
            self.cached_copy(&spec.name, known)
                .ok_or(Failed::Pack(FailureKind::Disconnected, why))
        };

        let source = open_source(&spec.source)
            .map_err(|e| Failed::Pack(FailureKind::Unsupported, e.to_string()))?;
        let offered = match source.versions(&spec.name) {
            Ok(offered) => offered,
            Err(e) => return cached(e.to_string()),
        };
        let newest = offered.iter().rev().find(|v| constraint.matches(v));
        let Some(newest) = newest else {
            return Err(Failed::Pack(
                FailureKind::Missing,
                format!("no release matching {}", spec.constraint),
            ));
        };
        let fetch = |version: &Version| {
            let r = PackRef {
                name: spec.name.clone(),
                version: version.clone(),
            };
            source.fetch(&r)
        };

        let Some(base) = base else {
            refuse_older(newest)?;
            return match fetch(newest) {
                Ok(bundle) => self.verified(&spec.name, newest, bundle),
                Err(e @ SourceError::Unavailable(_)) => cached(e.to_string()),
                Err(e) => Err(Failed::Pack(FailureKind::Rejected, e.to_string())),
            };
        };

        refuse_older(&base.version)?;
        let current = if offered.contains(&base.version) {
            match fetch(&base.version) {
                Ok(bundle) => {
                    let found = bundle.digest();
                    if found != base.digest {
                        return Err(Failed::Abort(SyncError::DigestMismatch {
                            pack: spec.name.clone(),
                            locked: base.digest.clone(),
                            found,
                        }));
                    }
                    self.verified(&spec.name, &base.version, bundle)?
                }
                Err(e) => cached(e.to_string())?,
            }
        } else if *newest < base.version {
            return Err(Failed::Pack(
                FailureKind::Downgrade,
                format!(
                    "the source offers at most {newest}; {} is locked",
                    base.version
                ),
            ));
        } else {
            cached(format!("{} is no longer offered", base.version))?
        };

        let floats =
            spec.pin == Pin::Floating && current.pack.manifest().class == PackClass::Security;
        let update = offered.iter().rev().find(|v| {
            floats && constraint.matches(v) && v.major == base.version.major && **v > base.version
        });
        let Some(version) = update else {
            return Ok(current);
        };
        let next = fetch(version)
            .map_err(|e| Failed::Pack(FailureKind::Rejected, e.to_string()))
            .and_then(|bundle| self.verified(&spec.name, version, bundle));
        match next {
            Ok(next) if next.pack.manifest().class == PackClass::Security => Ok(next),
            Ok(_) => Ok(Resolved {
                skipped: Some(format!("{version} is no longer a security pack")),
                ..current
            }),
            Err(Failed::Pack(_, why)) => Ok(Resolved {
                skipped: Some(why),
                ..current
            }),
            Err(abort) => Err(abort),
        }
    }

    fn verified(&self, name: &str, version: &Version, b: Bundle) -> Result<Resolved, Failed> {
        let bytes = b.to_bytes();
        let pack = VerifiedPack::verify(&bytes, &self.trust, self.options.now)
            .map_err(|e| Failed::Pack(FailureKind::Rejected, format!("{version}: {e}")))?;
        let manifest = pack.manifest();
        if manifest.name != name || Version::parse(&manifest.version).ok().as_ref() != Some(version)
        {
            return Err(Failed::Pack(
                FailureKind::Rejected,
                format!("asked for {name}@{version}, got {}", pack.id()),
            ));
        }
        Ok(Resolved {
            pack,
            bytes,
            cached: false,
            skipped: None,
        })
    }

    fn cached_copy(&self, name: &str, known: &Base) -> Option<Resolved> {
        let bytes = self.store.blob(&known.digest).ok()?;
        let pack = VerifiedPack::verify_installed(&bytes, &self.trust, self.options.now).ok()?;
        (pack.manifest().name == name && pack.digest() == known.digest).then_some(Resolved {
            pack,
            bytes,
            cached: true,
            skipped: None,
        })
    }
}

pub(crate) fn unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("packs"),
        }
    }

    /// The workstation's own lock, separate from any repository's.
    pub fn home_lock(&self) -> PathBuf {
        self.dir.with_file_name("mcli.lock")
    }

    pub(crate) fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    pub(crate) fn blob_path(&self, digest: &str) -> Option<PathBuf> {
        let name = digest.strip_prefix("sha256:")?;
        (name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| self.dir.join("blobs").join(format!("{name}.{EXTENSION}")))
    }

    pub(crate) fn blob(&self, digest: &str) -> io::Result<Vec<u8>> {
        use std::io::Read;
        let path = self
            .blob_path(digest)
            .ok_or_else(|| io::Error::other("bad digest"))?;
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_BUNDLE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(crate) fn state(&self) -> Result<State, String> {
        let path = self.state_path();
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(State {
                    format: 1,
                    ..State::default()
                })
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
            Ok(_) => {}
        }
        let bytes = read_limited(&path).map_err(|e| e.message)?;
        let state: State =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        match state.format {
            1 => Ok(state),
            other => Err(format!("{}: unknown format {other}", path.display())),
        }
    }

    /// Creates the directories and holds the writer lock until dropped.
    pub(crate) fn lock_writers(&self) -> io::Result<File> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.dir.join("blobs"))?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join("sync.lock"))?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
        // Left behind by a writer that was killed.
        for dir in [self.dir.clone(), self.dir.join("blobs")] {
            for entry in fs::read_dir(dir)?.flatten() {
                if entry.file_name().to_string_lossy().ends_with(".tmp") {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(file)
    }

    /// Resolves every configured pack, writes the lock and activates. A pack
    /// that fails keeps its previous entry. One sync runs at a time.
    pub fn sync(
        &self,
        config: &SourcesConfig,
        options: &SyncOptions,
    ) -> Result<SyncReport, SyncError> {
        config.check().map_err(|e| SyncError::Config(e.0))?;
        let io = |e: io::Error| SyncError::Io(format!("{}: {e}", self.dir.display()));
        let _guard = self.lock_writers().map_err(io)?;
        let mut state = self.state().map_err(SyncError::State)?;
        let old_lock = read_lock(&options.lock_path)?;
        let context = Context {
            store: self,
            trust: config.trust_root(),
            options,
        };

        let mut report = SyncReport::default();
        report.degraded.extend(context.trust.degraded());
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
        let mut packs = Vec::new();
        // Lock entries of failed packs: a failure does not move a pin.
        let mut pinned: BTreeMap<String, LockedPack> = BTreeMap::new();
        for spec in &config.packs {
            let name = &spec.name;
            let updating = match &options.update {
                Update::None => false,
                Update::All => true,
                Update::Pack(pack) => pack == name,
            };
            let locked = old_lock
                .as_ref()
                .and_then(|l| l.packs.iter().find(|p| &p.name == name));
            let previous = state
                .active
                .iter()
                .flatten()
                .find(|e| &e.name == name)
                .cloned();
            let from_lock = locked.and_then(|p| Base::new(&p.version, &p.digest, &p.signer));
            let from_state = previous
                .as_ref()
                .and_then(|e| Base::new(&e.version, &e.digest, &e.signer));
            let floor = [
                state.seen.get(name).and_then(|v| Version::parse(v).ok()),
                from_lock.as_ref().map(|b| b.version.clone()),
            ]
            .into_iter()
            .flatten()
            .max();
            let base = match updating {
                true => None,
                false => from_lock.as_ref().or(from_state.as_ref()),
            };

            let resolved = context
                .resolve(spec, base, from_state.as_ref(), floor.as_ref())
                .and_then(|r| match base {
                    Some(b) if b.signer != r.pack.signer().identity => Err(Failed::Pack(
                        FailureKind::Rejected,
                        format!("signed by {}, was {}", r.pack.signer().identity, b.signer),
                    )),
                    _ => Ok(r),
                });
            match resolved {
                Ok(r) => {
                    let version = r.pack.manifest().version.clone();
                    let digest = r.pack.digest().to_string();
                    let confirmed_at = match r.cached {
                        false => unix(options.now),
                        true => previous
                            .as_ref()
                            .filter(|e| e.digest == digest)
                            .map_or(0, |e| e.confirmed_at),
                    };
                    if let Some(message) = r.skipped {
                        report.degraded.push(format!("pack:{name}:rejected"));
                        report.failures.push(PackFailure {
                            name: name.clone(),
                            kind: FailureKind::Rejected,
                            message,
                        });
                    }
                    if r.cached {
                        report.degraded.push(format!("pack:{name}:cached"));
                    }
                    if r.pack.expired() {
                        report.degraded.push(format!("pack:{name}:expired"));
                    }
                    let before = locked
                        .map(|p| (&p.version, &p.digest))
                        .or(previous.as_ref().map(|e| (&e.version, &e.digest)));
                    if before != Some((&version, &digest)) {
                        report.changed.push(PackChange {
                            name: name.clone(),
                            from: before.map(|(v, _)| v.clone()),
                            to: version.clone(),
                        });
                    }
                    let path = self
                        .blob_path(&digest)
                        .ok_or_else(|| SyncError::State(format!("bad digest {digest}")))?;
                    // Rewritten if a cached copy was damaged.
                    if self.blob(&digest).ok().as_ref() != Some(&r.bytes) {
                        atomic_write(&path, &r.bytes, 0o600).map_err(io)?;
                    }
                    entries.insert(
                        name.clone(),
                        Entry {
                            name: name.clone(),
                            version,
                            digest,
                            signer: r.pack.signer().identity.clone(),
                            source: spec.source.clone(),
                            constraint: spec.constraint.clone(),
                            pin: match spec.pin {
                                Pin::Exact => "exact".into(),
                                Pin::Floating => "floating".into(),
                            },
                            confirmed_at,
                        },
                    );
                    packs.push(r.pack);
                }
                Err(Failed::Abort(e)) => return Err(e),
                Err(Failed::Pack(kind, message)) => {
                    report
                        .degraded
                        .push(format!("pack:{name}:{}", kind.label()));
                    report.failures.push(PackFailure {
                        name: name.clone(),
                        kind,
                        message,
                    });
                    if let Some(p) = locked {
                        pinned.insert(name.clone(), p.clone());
                    }
                    // The previous entry stays, even if it no longer verifies:
                    // `load` reports that, and dropping it here would loosen.
                    if let Some(entry) = previous {
                        if let Some(r) = from_state
                            .as_ref()
                            .and_then(|b| context.cached_copy(name, b))
                        {
                            packs.push(r.pack);
                        }
                        entries.insert(name.clone(), entry);
                    }
                }
            }
        }

        let resolved: Vec<_> = packs.iter().collect();
        let (snapshot, conflicts, _) = merge(&resolved, &BTreeSet::new());
        report.conflicts = conflicts;
        report.revision = (!packs.is_empty()).then_some(snapshot.revision);

        let elsewhere: BTreeSet<&str> =
            options.workspace.as_ref().map_or_else(BTreeSet::new, |w| {
                packs
                    .iter()
                    .filter(|p| !applies(p, w))
                    .map(|p| p.manifest().name.as_str())
                    .collect()
            });
        let mut locks: BTreeMap<&str, LockedPack> = entries
            .values()
            .map(|e| (e.name.as_str(), e.locked()))
            .collect();
        locks.extend(pinned.iter().map(|(n, p)| (n.as_str(), p.clone())));
        report.locked = locks
            .into_iter()
            .filter(|(name, _)| !elsewhere.contains(name))
            .map(|(_, p)| p)
            .collect();

        // Nothing resolved and nothing to keep is not a revision.
        let activate = options.activate && (!entries.is_empty() || config.packs.is_empty());
        if !entries.is_empty() || !pinned.is_empty() {
            // Before the state: a kill in between leaves a lock that is ahead,
            // which the next sync completes. Behind, it would be a downgrade.
            write_lock(&options.lock_path, old_lock, report.locked.clone())?;
        }
        if activate {
            for entry in entries.values() {
                let Ok(version) = Version::parse(&entry.version) else {
                    continue;
                };
                let higher = state
                    .seen
                    .get(&entry.name)
                    .and_then(|v| Version::parse(v).ok())
                    .is_some_and(|seen| seen > version);
                if !higher || options.allow_downgrade {
                    state.seen.insert(entry.name.clone(), entry.version.clone());
                }
            }
            state.active = Some(entries.into_values().collect());
            let bytes = serde_json::to_vec(&state).map_err(|e| SyncError::State(e.to_string()))?;
            atomic_write(&self.state_path(), &bytes, 0o600).map_err(io)?;
        }
        report.activated = activate;
        Ok(report)
    }

    /// The active revision from local files only, or `None` before the first
    /// activation. Signatures are checked against the trust configured now.
    pub fn load(
        &self,
        trust: &TrustRoot,
        options: &LoadOptions,
    ) -> Result<Option<Active>, LoadError> {
        let Some(entries) = self.state().map_err(LoadError::State)?.active else {
            return Ok(None);
        };
        let mut active = Active {
            packs: Vec::new(),
            stale: BTreeSet::new(),
            degraded: trust.degraded(),
        };
        let mut failures = Vec::new();
        for entry in entries {
            let pack = self
                .blob(&entry.digest)
                .map_err(|e| format!("cache: {e}"))
                .and_then(|bytes| {
                    VerifiedPack::verify_installed(&bytes, trust, options.now)
                        .map_err(|e| e.to_string())
                })
                .and_then(|p| {
                    let same = p.digest() == entry.digest && p.manifest().name == entry.name;
                    same.then_some(p)
                        .ok_or_else(|| "cache holds another pack".to_string())
                });
            match pack {
                Ok(pack) => {
                    let age = unix(options.now).saturating_sub(entry.confirmed_at);
                    let old = options.max_age.is_some_and(|max| age > max.as_secs());
                    let why = match (pack.expired(), old) {
                        (true, _) => Some("expired"),
                        (false, true) => Some("stale"),
                        _ => None,
                    };
                    if let Some(why) = why {
                        active.degraded.push(format!("pack:{}:{why}", entry.name));
                        active.stale.insert(entry.name.clone());
                    }
                    active.packs.push(pack);
                }
                Err(message) => {
                    active
                        .degraded
                        .push(format!("pack:{}:rejected", entry.name));
                    failures.push(PackFailure {
                        name: entry.name,
                        kind: FailureKind::Rejected,
                        message,
                    });
                }
            }
        }
        match failures.is_empty() {
            true => Ok(Some(active)),
            false => Err(LoadError::Rejected {
                failures,
                partial: Box::new(active),
            }),
        }
    }
}

fn read_lock(path: &Path) -> Result<Option<Lock>, SyncError> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(SyncError::Io(format!("{}: {e}", path.display()))),
        Ok(_) => {}
    }
    let bytes = read_limited(path).map_err(|e| SyncError::State(e.message))?;
    decode(Kind::Lock, &bytes)
        .map(Some)
        .map_err(|faults| SyncError::State(format!("{}: {}", path.display(), faults[0])))
}

/// Injected patterns and the ontology revision are carried over.
fn write_lock(path: &Path, old: Option<Lock>, packs: Vec<LockedPack>) -> Result<(), SyncError> {
    let mut lock = old.clone().unwrap_or(Lock {
        lock_version: 1,
        packs: Vec::new(),
        injected: Vec::new(),
        ontology_revision: None,
    });
    lock.packs = packs;
    if old.as_ref() == Some(&lock) {
        return Ok(());
    }
    let text = lock
        .canonical_json()
        .map_err(|e| SyncError::State(e.to_string()))?;
    atomic_write(path, text.as_bytes(), 0o644)
        .map_err(|e| SyncError::Io(format!("{}: {e}", path.display())))
}
