//! Unified diffs: making them, and applying them inside a workspace.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mcli_contracts::Patch;
use similar::TextDiff;

use crate::cache::hex;

#[derive(Debug)]
pub enum ApplyError {
    /// The target is not a regular file inside the workspace.
    Refused(&'static str),
    /// The file is no longer the content the patch was made from.
    BaseChanged,
    /// Not a one-file unified diff that fits the file.
    Malformed(&'static str),
    Io(std::io::Error),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(why) => write!(f, "patch refused: {why}"),
            Self::BaseChanged => f.write_str("the file changed since the patch was made"),
            Self::Malformed(why) => write!(f, "unusable diff: {why}"),
            Self::Io(e) => write!(f, "could not patch the file: {e}"),
        }
    }
}

impl std::error::Error for ApplyError {}

impl From<std::io::Error> for ApplyError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// The patch from `old` to `new`, only if applying it gives exactly `new`.
pub(crate) fn make(path: &str, old: &str, new: &str) -> Option<Patch> {
    let unified_diff = TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    let (target, result) = transform(old, &unified_diff).ok()?;
    (target == path && result == new).then(|| Patch {
        unified_diff,
        base_sha256: hex(old.as_bytes()),
    })
}

/// `@@ -start[,len] ...` as (start, len) of one side.
fn side(field: &str, sign: char) -> Option<(usize, usize)> {
    let field = field.strip_prefix(sign)?;
    match field.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((field.parse().ok()?, 1)),
    }
}

/// The diff's target path and `old` with the diff applied. Context must match
/// exactly and in place.
fn transform(old: &str, diff: &str) -> Result<(String, String), ApplyError> {
    let bad = ApplyError::Malformed;
    let mut lines = diff.split_inclusive('\n').peekable();
    let mut header = |mark: &str| {
        lines
            .next()
            .and_then(|l| l.strip_prefix(mark))
            .and_then(|l| l.strip_suffix('\n'))
            .ok_or(bad("no file header"))
    };
    header("--- a/")?;
    let target = header("+++ b/")?.to_owned();

    let base: Vec<&str> = old.split_inclusive('\n').collect();
    let mut at = 0;
    let mut out = String::with_capacity(old.len());
    while let Some(head) = lines.next() {
        let mut fields = head.split(' ');
        if fields.next() != Some("@@") {
            return Err(bad("expected a hunk"));
        }
        let (old_start, old_len) = fields
            .next()
            .and_then(|f| side(f, '-'))
            .ok_or(bad("bad hunk range"))?;
        let (_, new_len) = fields
            .next()
            .and_then(|f| side(f, '+'))
            .ok_or(bad("bad hunk range"))?;
        let start = old_start.saturating_sub(usize::from(old_len > 0));
        if start < at || start > base.len() {
            return Err(bad("hunk out of place"));
        }
        out.extend(base[at..start].iter().copied());
        at = start;

        let (mut removed, mut added) = (0, 0);
        while removed < old_len || added < new_len {
            let line = lines.next().ok_or(bad("short hunk"))?;
            let sign = line.chars().next().ok_or(bad("empty line"))?;
            let mut content = &line[sign.len_utf8()..];
            if lines.peek().is_some_and(|l| l.starts_with('\\')) {
                lines.next();
                content = content.strip_suffix('\n').unwrap_or(content);
            }
            if matches!(sign, ' ' | '-') {
                if base.get(at) != Some(&content) {
                    return Err(bad("context does not match"));
                }
                at += 1;
                removed += 1;
            }
            if matches!(sign, ' ' | '+') {
                out.push_str(content);
                added += 1;
            }
            if !matches!(sign, ' ' | '-' | '+') {
                return Err(bad("unknown line"));
            }
        }
    }
    out.extend(base[at..].iter().copied());
    Ok((target, out))
}

/// The file `name` means below `root`, following no link out of it.
fn inside(root: &Path, name: &str) -> Result<PathBuf, ApplyError> {
    let relative = Path::new(name);
    let plain = relative
        .components()
        .all(|c| matches!(c, Component::Normal(n) if !n.eq_ignore_ascii_case(".git")));
    if name.is_empty() || !plain {
        return Err(ApplyError::Refused("not a plain path below the workspace"));
    }
    let root = root.canonicalize()?;
    let path = root.join(relative);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(ApplyError::Refused("not a regular file"));
    }
    // Any link among the parents makes the resolved path differ.
    if path.canonicalize()? != path {
        return Err(ApplyError::Refused("the path goes through a link"));
    }
    Ok(path)
}

/// Applies `patch` below `workspace_root` and returns the file written. The
/// file is replaced atomically and keeps its permissions.
pub fn apply(workspace_root: &Path, patch: &Patch) -> Result<PathBuf, ApplyError> {
    let (path, new) = prepare(workspace_root, patch)?;
    replace(&path, new.as_bytes())?;
    Ok(path)
}

/// Whether [`apply`] would succeed on the file as it is now. Writes nothing.
pub fn check(workspace_root: &Path, patch: &Patch) -> Result<(), ApplyError> {
    prepare(workspace_root, patch).map(drop)
}

/// The file the patch names and what it would hold.
fn prepare(workspace_root: &Path, patch: &Patch) -> Result<(PathBuf, String), ApplyError> {
    let target = target(patch).ok_or(ApplyError::Malformed("no file header"))?;
    let path = inside(workspace_root, target)?;
    let old = fs::read(&path)?;
    if hex(&old) != patch.base_sha256 {
        return Err(ApplyError::BaseChanged);
    }
    let old = String::from_utf8(old).map_err(|_| ApplyError::Malformed("not UTF-8"))?;
    let (_, new) = transform(&old, &patch.unified_diff)?;
    Ok((path, new))
}

/// The path the patch writes, as its header names it.
pub fn target(patch: &Patch) -> Option<&str> {
    patch.unified_diff.lines().nth(1)?.strip_prefix("+++ b/")
}

fn replace(path: &Path, content: &[u8]) -> Result<(), ApplyError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or(ApplyError::Refused("no parent"))?;
    let temporary = parent.join(format!(
        ".mcli-patch-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let permissions = fs::metadata(path)?.permissions();
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(content)?;
        file.set_permissions(permissions)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?)
}
