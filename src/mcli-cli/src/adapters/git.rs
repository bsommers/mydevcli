//! What git is about to commit or push, read from git itself.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use mcli_agent::lineage::{CommitFile, MAX_COMMIT_FILES};
use mcli_contracts::{FileStatus, StagedFile};
pub use mcli_domain::verbs::Changes;
use mcli_domain::verbs::{Tracked, TrackedFile};

use super::AdapterError;

/// The schema's limit; a longer path would get the whole request refused.
const MAX_PATH: usize = 1024;
const SYMLINK: &str = "120000";
const SUBMODULE: &str = "160000";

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
        collect(&published(root, local, &not)?, &mut seen, &mut changes);
    }
    Ok(changes)
}

/// Every change `tip` has that `not` (a commit, or a `--remotes` pattern) lacks.
fn published(root: &Path, tip: &str, not: &str) -> Result<Vec<u8>, AdapterError> {
    git(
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
            tip,
            "--not",
            not,
            "--",
        ],
    )
}

/// The commit `rev` names. It is never read by git as an option.
pub fn resolve(root: &Path, rev: &str) -> Result<String, AdapterError> {
    let spec = format!("{rev}^{{commit}}");
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ],
    )
    .map(|out| String::from_utf8_lossy(&out).trim().to_string())
    .map_err(|_| AdapterError(format!("{rev:?} does not name a commit")))
}

/// What `from..to`, both resolved commits, would publish.
pub fn range(root: &Path, from: &str, to: &str) -> Result<Changes, AdapterError> {
    let mut changes = Changes::default();
    let raw = published(root, to, from)?;
    collect(&raw, &mut BTreeSet::new(), &mut changes);
    Ok(changes)
}

/// The commit and file changes `branch` has that `remote` is not known to hold.
pub fn outgoing(root: &Path, remote: &str, branch: &str) -> Result<Changes, AdapterError> {
    let mut changes = Changes::default();
    let not = format!("--remotes={remote}");
    let raw = published(root, &format!("refs/heads/{branch}"), &not)?;
    collect(&raw, &mut BTreeSet::new(), &mut changes);
    Ok(changes)
}

/// One line for each of those commits, newest first, at most `max`.
pub fn outgoing_commits(
    root: &Path,
    remote: &str,
    branch: &str,
    max: usize,
) -> Result<Vec<String>, AdapterError> {
    let raw = git(
        root,
        &[
            "log",
            "--no-show-signature",
            "--format=%h %s",
            &format!("--max-count={max}"),
            &format!("refs/heads/{branch}"),
            "--not",
            &format!("--remotes={remote}"),
            "--",
        ],
    )?;
    Ok(String::from_utf8_lossy(&raw)
        .lines()
        .map(str::to_owned)
        .collect())
}

pub fn merging(root: &Path) -> bool {
    git(root, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).is_ok()
}

/// The configured remote and local branch named, or else the current branch and
/// where git would push it. A name that is neither is refused, so no URL, path
/// or refspec reaches `git push`.
pub fn target(
    root: &Path,
    remote: Option<&str>,
    branch: Option<&str>,
) -> Result<(String, String), AdapterError> {
    let branch = match branch {
        Some(branch) => branch.to_owned(),
        None => git(root, &["symbolic-ref", "--quiet", "HEAD"])
            .ok()
            .and_then(|out| {
                let head = String::from_utf8(out).ok()?;
                Some(head.trim_end().strip_prefix("refs/heads/")?.to_owned())
            })
            .ok_or_else(|| AdapterError("HEAD is not on a branch".into()))?,
    };
    let full = format!("refs/heads/{branch}");
    // `show-ref` takes exact ref names only, never a revision such as `main~1`.
    git(root, &["show-ref", "--verify", "--quiet", &full])
        .map_err(|_| AdapterError(format!("{branch:?} is not a local branch")))?;
    let remote = match remote {
        Some(remote) => remote.to_owned(),
        None => {
            let set = git(
                root,
                &["for-each-ref", "--format=%(push:remotename)", &full],
            )?;
            match String::from_utf8_lossy(&set).trim_end() {
                "" => "origin".to_owned(),
                name => name.to_owned(),
            }
        }
    };
    let known = git(root, &["remote"])?;
    if !String::from_utf8_lossy(&known)
        .lines()
        .any(|name| name == remote)
    {
        return Err(AdapterError(format!(
            "{remote:?} is not a configured remote"
        )));
    }
    Ok((remote, branch))
}

/// `git commit` or `git push`, on the terminal. With `quiet_stdout`, what git
/// and the hooks print on stdout goes to stderr instead, keeping stdout for the result.
fn write(dir: &Path, args: &[&str], quiet_stdout: bool) -> Result<(), AdapterError> {
    let mut command = Command::new("git");
    command.args(args).current_dir(dir);
    if quiet_stdout {
        command.stdout(std::io::stderr());
    }
    let status = command
        .status()
        .map_err(|e| AdapterError(format!("cannot run git: {e}")))?;
    match status.success() {
        true => Ok(()),
        false => Err(AdapterError(format!("git {} failed: {status}", args[0]))),
    }
}

/// Commits the index as it is. `message` is one `--message=` or `--file=`
/// argument, relative to `cwd`; without one git opens the editor.
pub fn commit(cwd: &Path, message: Option<&str>) -> Result<(), AdapterError> {
    let mut args = vec!["commit"];
    args.extend(message);
    write(cwd, &args, message.is_some())
}

/// `branch` to the same name on `remote`: no force, delete, mirror or tags.
pub fn push(root: &Path, remote: &str, branch: &str) -> Result<(), AdapterError> {
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    write(
        root,
        &[
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            remote,
            &refspec,
        ],
        true,
    )
}

/// Whether `dir` is inside a worktree, rather than a bare one or no repository.
pub fn in_worktree(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|out| out.starts_with(b"true"))
}

/// One line of `--raw -z`.
struct Record<'a> {
    mode: String,
    old: String,
    new: String,
    status: u8,
    path: &'a [u8],
}

/// Parse `--raw -z`: `:<mode> <mode> <sha> <sha> <status>` then one path, or two
/// for a rename.
fn records(raw: &[u8]) -> Vec<Record<'_>> {
    let mut records = Vec::new();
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
        records.push(Record {
            mode: mode.to_string(),
            old: old.to_string(),
            new: new.to_string(),
            status: status.bytes().next().unwrap_or_default(),
            path,
        });
    }
    records
}

fn collect(raw: &[u8], seen: &mut BTreeSet<(String, String, bool)>, changes: &mut Changes) {
    for record in records(raw) {
        let (status, sha) = match record.status {
            b'A' | b'C' => (FileStatus::Added, &record.new),
            b'D' => (FileStatus::Deleted, &record.old),
            b'R' => (FileStatus::Renamed, &record.new),
            _ => (FileStatus::Modified, &record.new),
        };
        let path = match std::str::from_utf8(record.path) {
            Ok(path) if !path.is_empty() && path.chars().count() <= MAX_PATH => path,
            _ => {
                changes
                    .unsendable
                    .push(String::from_utf8_lossy(record.path).into_owned());
                continue;
            }
        };
        // A removal must not stand in for the addition of the same blob.
        let removed = status == FileStatus::Deleted;
        if !seen.insert((path.to_string(), sha.to_string(), removed)) {
            continue;
        }
        if record.mode == SYMLINK {
            changes.symlinks.insert(path.to_string());
        }
        changes.staged.push(StagedFile {
            path: path.to_string(),
            status,
            blob_sha: sha.to_string(),
        });
    }
}

/// The files a commit left behind, against its first parent.
pub struct Commit {
    pub id: String,
    pub files: Vec<CommitFile>,
    /// Files that could not be named.
    pub skipped: u64,
}

/// What `HEAD` added or changed.
pub fn committed(root: &Path) -> Result<Commit, AdapterError> {
    let id = git(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let id = String::from_utf8_lossy(&id).trim().to_string();
    let files = changed(root, &id)?;
    let (mut kept, mut skipped) = (Vec::new(), 0);
    for file in files {
        match file {
            Some(file) if kept.len() < MAX_COMMIT_FILES => kept.push(file),
            _ => skipped += 1,
        }
    }
    Ok(Commit {
        id,
        files: kept,
        skipped,
    })
}

/// The files `commit` added or changed; `None` for one whose path cannot be
/// carried. Deletions and submodules leave no file.
pub fn changed(root: &Path, commit: &str) -> Result<Vec<Option<CommitFile>>, AdapterError> {
    let raw = git(
        root,
        &[
            "log",
            "-1",
            "--raw",
            "-z",
            "--no-abbrev",
            "-M",
            "--root",
            "--format=",
            "--no-show-signature",
            "--diff-merges=first-parent",
            commit,
            "--",
        ],
    )?;
    Ok(records(&raw)
        .into_iter()
        .filter(|r| r.status != b'D' && r.mode != SUBMODULE)
        .map(|r| {
            let path = std::str::from_utf8(r.path).ok()?;
            let known = !r.old.bytes().all(|b| b == b'0');
            Some(CommitFile {
                path: path.to_string(),
                from: (known && r.old != r.new).then_some(r.old),
                blob: r.new,
            })
        })
        .collect())
}

/// Every file the index tracks, with its size, read without checking anything out.
pub fn tracked(root: &Path) -> Result<Tracked, AdapterError> {
    let raw = git(root, &["ls-files", "-s", "-z"])?;
    let mut tracked = Tracked::default();
    let mut shas: Vec<(String, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in raw.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&entry[..tab]).into_owned();
        let fields: Vec<&str> = meta.split(' ').collect();
        let [mode, sha, _stage] = fields[..] else {
            continue;
        };
        let path = match std::str::from_utf8(&entry[tab + 1..]) {
            Ok(path) if !path.is_empty() && path.chars().count() <= MAX_PATH => path,
            _ => {
                tracked
                    .unsendable
                    .push(String::from_utf8_lossy(&entry[tab + 1..]).into_owned());
                continue;
            }
        };
        // A conflicted path has several entries.
        if !seen.insert(path.to_string()) {
            continue;
        }
        if mode == SUBMODULE {
            tracked.submodules.insert(path.to_string());
            tracked.files.push(TrackedFile {
                path: path.into(),
                blob_sha: sha.into(),
                size: 0,
            });
            continue;
        }
        if mode == SYMLINK {
            tracked.symlinks.insert(path.to_string());
        }
        shas.push((path.to_string(), sha.to_string()));
    }
    let sizes = sizes(root, shas.iter().map(|(_, sha)| sha.as_str()))?;
    for ((path, sha), size) in shas.into_iter().zip(sizes) {
        tracked.files.push(TrackedFile {
            path,
            blob_sha: sha,
            size,
        });
    }
    Ok(tracked)
}

/// The size of each object, in order, from one `git cat-file --batch-check`.
fn sizes<'a>(root: &Path, shas: impl Iterator<Item = &'a str>) -> Result<Vec<u64>, AdapterError> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let failed = || AdapterError("cannot read file sizes from git".into());
    let mut child = Command::new("git")
        .args(["cat-file", "--batch-check=%(objectsize)"])
        .current_dir(root)
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let mut stdin = child.stdin.take().ok_or_else(failed)?;
    let input: Vec<String> = shas.map(str::to_owned).collect();
    // Written on its own thread, so neither pipe can fill while the other waits.
    let writer = std::thread::spawn(move || {
        for sha in &input {
            if writeln!(stdin, "{sha}").is_err() {
                break;
            }
        }
    });
    let mut sizes = Vec::new();
    let stdout = child.stdout.take().ok_or_else(failed)?;
    for line in BufReader::new(stdout).lines() {
        // A missing object (a partial clone) has no size: leave it unread.
        sizes.push(
            line.map_err(|_| failed())?
                .trim()
                .parse()
                .unwrap_or(u64::MAX),
        );
    }
    let _ = writer.join();
    let _ = child.wait();
    Ok(sizes)
}
