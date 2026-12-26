//! Patches a hook offered, kept below the mcli home for `mcli patch apply`.
//!
//! A hook never applies one itself (G8). The id is a digest of the record, so a
//! saved patch that was changed afterwards is refused.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mcli_contracts::Patch;
use mcli_core::McliHome;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Oldest patches beyond this many are removed.
const MAX_PATCHES: usize = 64;
const MAX_RECORD: u64 = 8 * 1024 * 1024;
const ID_LEN: usize = 16;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Saved {
    pub workspace_root: String,
    pub unified_diff: String,
    pub base_sha256: String,
}

impl Saved {
    pub fn patch(&self) -> Patch {
        Patch {
            unified_diff: self.unified_diff.clone(),
            base_sha256: self.base_sha256.clone(),
        }
    }
}

fn id_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(ID_LEN / 2)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn dir(home: &McliHome) -> PathBuf {
    home.root().join("patches")
}

/// Ours, a real directory, and closed to others.
fn private_dir(home: &McliHome) -> io::Result<PathBuf> {
    home.ensure().map_err(|e| io::Error::other(e.message))?;
    let dir = dir(home);
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::Error::other(format!(
            "{} is not a directory of yours",
            dir.display()
        )));
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

/// Writes `bytes` so that `path` holds the old content or the new, never part.
pub(crate) fn replace(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mut name = path
        .file_name()
        .ok_or_else(|| io::Error::other("not a file name"))?
        .to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Saves the patch and returns its id.
pub(crate) fn save(home: &McliHome, root: &str, patch: &Patch) -> io::Result<String> {
    let bytes = serde_json::to_vec(&Saved {
        workspace_root: root.to_owned(),
        unified_diff: patch.unified_diff.clone(),
        base_sha256: patch.base_sha256.clone(),
    })?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(io::Error::other("the patch is too large"));
    }
    let dir = private_dir(home)?;
    let id = id_of(&bytes);
    let path = dir.join(format!("{id}.json"));
    replace(&path, &bytes, 0o600)?;
    prune(&dir, &path);
    Ok(id)
}

/// Best effort: a patch that stays costs only space.
fn prune(dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut others: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != keep)
        .filter_map(|p| Some((fs::symlink_metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    others.sort();
    let excess = (others.len() + 1).saturating_sub(MAX_PATCHES);
    for (_, path) in others.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

#[derive(Debug)]
pub(crate) enum LoadError {
    BadId,
    Missing,
    /// Not the record the id names, or not a file only we can write.
    Tampered,
    Io(io::Error),
}

pub(crate) fn load(home: &McliHome, id: &str) -> Result<Saved, LoadError> {
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if id.len() != ID_LEN || !id.bytes().all(hex) {
        return Err(LoadError::BadId);
    }
    let path = dir(home).join(format!("{id}.json"));
    let meta = fs::symlink_metadata(&path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => LoadError::Missing,
        _ => LoadError::Io(e),
    })?;
    let me = rustix::process::geteuid().as_raw();
    if !meta.is_file() || meta.uid() != me || meta.mode() & 0o022 != 0 {
        return Err(LoadError::Tampered);
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .and_then(|f| f.take(MAX_RECORD + 1).read_to_end(&mut bytes))
        .map_err(LoadError::Io)?;
    if id_of(&bytes) != id {
        return Err(LoadError::Tampered);
    }
    serde_json::from_slice(&bytes).map_err(|_| LoadError::Tampered)
}
