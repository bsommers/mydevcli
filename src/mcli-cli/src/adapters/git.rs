//! What git is about to commit or push, read from git itself.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use mcli_contracts::{FileStatus, StagedFile};

use super::AdapterError;

/// The schema's limit; a longer path would get the whole request refused.
const MAX_PATH: usize = 1024;
const SYMLINK: &str = "120000";

#[derive(Default)]
pub struct Changes {
    pub staged: Vec<StagedFile>,
    /// Those of `staged` that are symlinks.
    pub symlinks: BTreeSet<String>,
    /// Paths the contract cannot carry.
    pub unsendable: Vec<String>,
}

fn git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, AdapterError> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| AdapterError(format!("cannot run git: {e}")))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(AdapterError(format!("git {} failed", args[0])))
    }
}

/// The index against `HEAD`. Git points `GIT_INDEX_FILE` at the one being
/// committed, so a partial commit shows what it will record.
pub fn staged(root: &Path) -> Result<Changes, AdapterError> {
    let raw = git(
        root,
        &[
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "-M",
            "--no-ext-diff",
        ],
    )?;
    let mut changes = Changes::default();
    collect(&raw, &mut BTreeSet::new(), &mut changes);
    Ok(changes)
}

/// Every blob the push would publish, including ones a later commit removes.
/// `refs` is what git writes to a `pre-push` hook.
pub fn pushed(root: &Path, remote: &str, refs: &str) -> Result<Changes, AdapterError> {
    let mut changes = Changes::default();
    let mut seen = BTreeSet::new();
    let zero = |sha: &str| sha.bytes().all(|b| b == b'0');
    for line in refs.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let [_, local, _, theirs] = fields[..] else {
            return Err(AdapterError("unreadable ref list from git".into()));
        };
        if zero(local) {
            continue; // a deletion publishes nothing
        }
        let known = !zero(theirs) && git(root, &["cat-file", "-e", theirs]).is_ok();
        let not = if known {
            theirs.to_string()
        } else {
            format!("--remotes={remote}")
        };
        let raw = git(
            root,
            &[
                "log",
                "--raw",
                "-z",
                "--no-abbrev",
                "-M",
                "--root",
                "--format=",
                "--no-show-signature",
                "--diff-merges=first-parent",
                local,
                "--not",
                &not,
                "--",
            ],
        )?;
        collect(&raw, &mut seen, &mut changes);
    }
    Ok(changes)
}

/// Parse `--raw -z`: `:<mode> <mode> <sha> <sha> <status>` then one path, or two
/// for a rename.
fn collect(raw: &[u8], seen: &mut BTreeSet<(String, String, bool)>, changes: &mut Changes) {
    let mut fields = raw.split(|b| *b == 0);
    while let Some(field) = fields.next() {
        let field = String::from_utf8_lossy(field);
        let Some(meta) = field.trim_start_matches('\n').strip_prefix(':') else {
            continue;
        };
        let meta: Vec<&str> = meta.split(' ').collect();
        let [_, mode, old, new, status] = meta[..] else {
            continue;
        };
        let mut path = fields.next().unwrap_or_default();
        if status.starts_with(['R', 'C']) {
            path = fields.next().unwrap_or_default();
        }
        let (status, sha) = match status.as_bytes().first() {
            Some(b'A' | b'C') => (FileStatus::Added, new),
            Some(b'D') => (FileStatus::Deleted, old),
            Some(b'R') => (FileStatus::Renamed, new),
            _ => (FileStatus::Modified, new),
        };
        let path = match std::str::from_utf8(path) {
            Ok(path) if !path.is_empty() && path.chars().count() <= MAX_PATH => path,
            _ => {
                changes
                    .unsendable
                    .push(String::from_utf8_lossy(path).into_owned());
                continue;
            }
        };
        // A removal must not stand in for the addition of the same blob.
        let removed = status == FileStatus::Deleted;
        if !seen.insert((path.to_string(), sha.to_string(), removed)) {
            continue;
        }
        if mode == SYMLINK {
            changes.symlinks.insert(path.to_string());
        }
        changes.staged.push(StagedFile {
            path: path.to_string(),
            status,
            blob_sha: sha.to_string(),
        });
    }
}
