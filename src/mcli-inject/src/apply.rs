//! Looking at the workspace and writing to it. Every directory is opened one
//! name at a time without following links, so a link put there between planning
//! and writing is not followed either.

use std::fmt::Display;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mcli_contracts::{decode, Injected, InjectedFile, Kind, Lock, MAX_DOCUMENT_BYTES};
use rustix::fs::{self, AtFlags, FlockOperation, Mode, OFlags, CWD};
use rustix::io::Errno;
use serde::Serialize;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::{invalid, io, ErrorKind, InjectError};

const LOCK: &str = "mcli.lock";
/// A larger file is not compared or replaced.
const MAX_EXISTING: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Create,
    /// The file already holds these bytes.
    Unchanged,
    /// The file differs; [`Plan::apply`] refuses without `force`.
    Conflict,
    /// A conflict that `force` replaced.
    Overwrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedFile {
    /// Relative to the workspace root.
    pub path: String,
    pub action: Action,
    pub sha256: String,
}

/// A file that was written, by git blob id, for provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenFile {
    pub path: String,
    pub blob: String,
    /// What it replaced.
    pub from: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Applied {
    pub files: Vec<PlannedFile>,
    pub written: Vec<WrittenFile>,
    /// A file or the lock was written.
    pub changed: bool,
    /// `sha256:…` of the lock as it now is.
    pub lock_digest: String,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub pattern_id: String,
    pub version: String,
    pub concepts: Vec<String>,
    pub root: PathBuf,
    pub files: Vec<PlannedFile>,
    contents: Vec<Vec<u8>>,
}

struct Existing {
    bytes: Vec<u8>,
    mode: u32,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// As git names a file's content.
fn blob(content: &[u8]) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", content.len()));
    hash.update(content);
    hex(&hash.finalize())
}

fn at(path: &str, e: impl Display) -> InjectError {
    io(path, e)
}

/// The directory `dirs` under `root`, or `None` if it is not there. With
/// `made`, missing directories are created and listed in it.
fn open_dir(
    root: &OwnedFd,
    dirs: &[&str],
    mut made: Option<&mut Vec<String>>,
) -> Result<Option<OwnedFd>, InjectError> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut here = root.try_clone().map_err(|e| io("workspace", e))?;
    for (i, name) in dirs.iter().enumerate() {
        let path = || dirs[..=i].join("/");
        let mut next = fs::openat(&here, *name, flags, Mode::empty());
        if let (Err(Errno::NOENT), Some(made)) = (&next, made.as_deref_mut()) {
            match fs::mkdirat(&here, *name, Mode::from_raw_mode(0o755)) {
                Ok(()) => made.push(path()),
                Err(Errno::EXIST) => {}
                Err(e) => return Err(at(&path(), e)),
            }
            next = fs::openat(&here, *name, flags, Mode::empty());
        }
        here = match next {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(Errno::LOOP | Errno::NOTDIR) => {
                return Err(invalid(format!(
                    "{}: a link or a file is in the way",
                    path()
                )))
            }
            Err(e) => return Err(at(&path(), e)),
        };
    }
    Ok(Some(here))
}

/// The regular file `name` in `dir`, or `None`.
fn read(
    dir: &OwnedFd,
    name: &str,
    path: &str,
    limit: usize,
) -> Result<Option<Existing>, InjectError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let refused = || invalid(format!("{path}: not a regular file"));
    let file = match fs::openat(dir, name, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::LOOP) => return Err(refused()),
        Err(e) => return Err(at(path, e)),
    };
    let meta = file.metadata().map_err(|e| at(path, e))?;
    if !meta.is_file() {
        return Err(refused());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| at(path, e))?;
    if bytes.len() > limit {
        return Err(invalid(format!("{path}: too large to replace")));
    }
    let mode = std::os::unix::fs::MetadataExt::mode(&meta) & 0o777;
    Ok(Some(Existing { bytes, mode }))
}

fn split(path: &str) -> (Vec<&str>, &str) {
    let mut dirs: Vec<&str> = path.split('/').collect();
    let name = dirs.pop().unwrap_or_default();
    (dirs, name)
}

fn current(root: &OwnedFd, path: &str) -> Result<Option<Existing>, InjectError> {
    let (dirs, name) = split(path);
    match open_dir(root, &dirs, None)? {
        Some(dir) => read(&dir, name, path, MAX_EXISTING),
        None => Ok(None),
    }
}

fn action(existing: Option<&Existing>, content: &[u8]) -> Action {
    match existing {
        None => Action::Create,
        Some(e) if e.bytes == content => Action::Unchanged,
        Some(_) => Action::Conflict,
    }
}

fn open_root(root: &Path) -> Result<OwnedFd, InjectError> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    fs::openat(CWD, root, flags, Mode::empty()).map_err(|e| io("workspace root", e))
}

/// One file of a transaction.
struct Staged {
    path: String,
    dir: OwnedFd,
    name: String,
    temp: String,
    /// What is replaced.
    old: Option<Existing>,
    backup: Option<String>,
    done: bool,
}

fn scratch(kind: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!(
        ".mcli-inject.{}.{}.{kind}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// Write `content` beside its destination.
fn stage(
    root: &OwnedFd,
    path: &str,
    content: &[u8],
    old: Option<Existing>,
    made: &mut Vec<String>,
) -> Result<Staged, InjectError> {
    let (dirs, name) = split(path);
    let dir =
        open_dir(root, &dirs, Some(made))?.ok_or_else(|| at(path, "its directory went away"))?;
    let temp = scratch("new");
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = fs::openat(&dir, &temp, flags, Mode::from_raw_mode(0o644)).map_err(|e| at(path, e))?;
    let mut file = File::from(fd);
    let written = (|| {
        if let Some(old) = &old {
            fs::fchmod(&file, Mode::from_raw_mode(old.mode as _))?;
        }
        file.write_all(content)?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = fs::unlinkat(&dir, &temp, AtFlags::empty());
        return Err(at(path, e));
    }
    Ok(Staged {
        path: path.into(),
        dir,
        name: name.into(),
        temp,
        old,
        backup: None,
        done: false,
    })
}

/// Put a staged file in place, only over what was planned for.
fn commit(s: &mut Staged) -> Result<(), InjectError> {
    let changed = || InjectError {
        kind: ErrorKind::Conflict,
        message: format!("{}: changed while it was being written", s.path),
    };
    let failed = |e: Errno| match e {
        Errno::EXIST => changed(),
        e => at(&s.path, e),
    };
    match &s.old {
        // Unlike a rename, a link never replaces anything.
        None => fs::linkat(&s.dir, &s.temp, &s.dir, &s.name, AtFlags::empty()).map_err(failed)?,
        Some(old) => {
            let now = read(&s.dir, &s.name, &s.path, MAX_EXISTING)?;
            if now.is_none_or(|n| n.bytes != old.bytes) {
                return Err(changed());
            }
            let backup = scratch("old");
            fs::linkat(&s.dir, &s.name, &s.dir, &backup, AtFlags::empty()).map_err(failed)?;
            s.backup = Some(backup);
            fs::renameat(&s.dir, &s.temp, &s.dir, &s.name).map_err(failed)?;
        }
    }
    s.done = true;
    Ok(())
}

fn roll_back(root: &OwnedFd, staged: &[Staged], made: &[String]) {
    for s in staged.iter().rev() {
        let undone = match (s.done, &s.backup) {
            (true, Some(backup)) => fs::renameat(&s.dir, backup, &s.dir, &s.name),
            (true, None) => fs::unlinkat(&s.dir, &s.name, AtFlags::empty()),
            (false, Some(backup)) => fs::unlinkat(&s.dir, backup, AtFlags::empty()),
            (false, None) => Ok(()),
        };
        if let Err(e) = undone {
            tracing::error!(error = %e, "a file of a failed injection could not be put back");
        }
        let _ = fs::unlinkat(&s.dir, &s.temp, AtFlags::empty());
    }
    for path in made.iter().rev() {
        let (dirs, name) = split(path);
        if let Ok(Some(dir)) = open_dir(root, &dirs, None) {
            // Fails, rightly, if someone else has put something in it.
            let _ = fs::unlinkat(&dir, name, AtFlags::REMOVEDIR);
        }
    }
}

fn finish(staged: &[Staged]) {
    for s in staged {
        for left in [Some(&s.temp), s.backup.as_ref()].into_iter().flatten() {
            let _ = fs::unlinkat(&s.dir, left, AtFlags::empty());
        }
        let _ = fs::fsync(&s.dir);
    }
}

impl Plan {
    pub(crate) fn new(
        root: PathBuf,
        pattern_id: String,
        version: String,
        concepts: Vec<String>,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, InjectError> {
        let dir = open_root(&root)?;
        let mut planned = Vec::new();
        let mut contents = Vec::new();
        for (path, content) in files {
            let existing = current(&dir, &path)?;
            planned.push(PlannedFile {
                action: action(existing.as_ref(), &content),
                sha256: hex(&Sha256::digest(&content)),
                path,
            });
            contents.push(content);
        }
        Ok(Self {
            pattern_id,
            version,
            concepts,
            root,
            files: planned,
            contents,
        })
    }

    /// The lock with this injection in it.
    fn locked(&self, old: Option<&[u8]>) -> Result<String, InjectError> {
        let mut lock: Lock = match old {
            None => Lock {
                lock_version: 1,
                packs: Vec::new(),
                injected: Vec::new(),
                ontology_revision: None,
            },
            Some(bytes) => decode(Kind::Lock, bytes)
                .map_err(|_| invalid(format!("{LOCK} is not a valid lock")))?,
        };
        let ours = |path: &str| self.files.iter().any(|f| f.path == path);
        let mut files = Vec::new();
        lock.injected.retain_mut(|entry| {
            if entry.pattern_id != self.pattern_id {
                return true;
            }
            entry.files.retain(|f| !ours(&f.path));
            if entry.version == self.version {
                files.append(&mut entry.files);
                return false;
            }
            !entry.files.is_empty()
        });
        files.extend(self.files.iter().map(|f| InjectedFile {
            path: f.path.clone(),
            sha256: f.sha256.clone(),
        }));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        lock.injected.push(Injected {
            pattern_id: self.pattern_id.clone(),
            version: self.version.clone(),
            files,
        });
        lock.injected
            .sort_by(|a, b| (&a.pattern_id, &a.version).cmp(&(&b.pattern_id, &b.version)));
        let text = lock.canonical_json().map_err(|e| io(LOCK, e))?;
        // What is written must be readable again.
        if text.len() > MAX_DOCUMENT_BYTES || decode::<Lock>(Kind::Lock, text.as_bytes()).is_err() {
            return Err(invalid(format!(
                "{LOCK} cannot record this pattern: its version or the lock's size"
            )));
        }
        Ok(text)
    }

    /// Writes every file that differs and records the pattern in `mcli.lock`,
    /// or changes nothing. `judge` sees each file's path under the root and its
    /// content first, and one refusal refuses all, with or without `force`. A
    /// conflict is refused without `force`.
    pub fn apply(
        &self,
        force: bool,
        judge: impl FnMut(&str, &[u8]) -> Result<(), String>,
    ) -> Result<Applied, InjectError> {
        self.apply_observed(force, judge, |_| {})
    }

    /// `apply`, telling `before` each path just before it is put in place, so a
    /// test can get in the way.
    #[doc(hidden)]
    pub fn apply_observed(
        &self,
        force: bool,
        mut judge: impl FnMut(&str, &[u8]) -> Result<(), String>,
        mut before: impl FnMut(&str),
    ) -> Result<Applied, InjectError> {
        for (file, content) in self.files.iter().zip(&self.contents) {
            judge(&file.path, content).map_err(|message| InjectError {
                kind: ErrorKind::Denied,
                message,
            })?;
        }
        let root = open_root(&self.root)?;
        // One injection at a time in a workspace; released when `root` closes.
        fs::flock(&root, FlockOperation::LockExclusive).map_err(|e| io("workspace", e))?;
        let old_lock = read(&root, LOCK, LOCK, MAX_DOCUMENT_BYTES)?;
        let new_lock = self.locked(old_lock.as_ref().map(|l| &*l.bytes))?;

        // The workspace may have changed since planning.
        let mut files = self.files.clone();
        let mut writes = Vec::new();
        for (file, content) in files.iter_mut().zip(&self.contents) {
            let existing = current(&root, &file.path)?;
            file.action = action(existing.as_ref(), content);
            if file.action == Action::Conflict {
                if !force {
                    return Err(InjectError {
                        kind: ErrorKind::Conflict,
                        message: format!("{}: exists and differs from the pattern", file.path),
                    });
                }
                file.action = Action::Overwrite;
            }
            if file.action != Action::Unchanged {
                writes.push((file.path.clone(), content.as_slice(), existing));
            }
        }
        let written: Vec<WrittenFile> = writes
            .iter()
            .map(|(path, content, old)| WrittenFile {
                path: path.clone(),
                blob: blob(content),
                from: old.as_ref().map(|o| blob(&o.bytes)),
            })
            .collect();
        if old_lock.as_ref().map(|l| &*l.bytes) != Some(new_lock.as_bytes()) {
            writes.push((LOCK.into(), new_lock.as_bytes(), old_lock));
        }

        let changed = !writes.is_empty();
        let mut made = Vec::new();
        let mut staged = Vec::new();
        let done = writes
            .into_iter()
            .try_for_each(|(path, content, old)| {
                staged.push(stage(&root, &path, content, old, &mut made)?);
                Ok(())
            })
            .and_then(|()| {
                staged.iter_mut().try_for_each(|s| {
                    before(&s.path);
                    commit(s)
                })
            });
        if let Err(e) = done {
            roll_back(&root, &staged, &made);
            return Err(e);
        }
        finish(&staged);
        Ok(Applied {
            files,
            written,
            changed,
            lock_digest: format!("sha256:{}", hex(&Sha256::digest(new_lock.as_bytes()))),
        })
    }
}
