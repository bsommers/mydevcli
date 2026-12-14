//! Keep request paths inside the workspace.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use mcli_contracts::{HookEvalRequest, Payload};

/// Longest request path, in bytes (Linux `PATH_MAX`).
const MAX_PATH_BYTES: usize = 4096;
/// Symlinks followed for one path before it counts as a loop (as Linux does).
const MAX_LINKS: u32 = 40;

/// Why a path was refused. Never echoes file contents.
#[derive(Debug, PartialEq, Eq)]
pub struct PathRefused(pub String);

/// Every path in the payload must resolve inside `workspace_root`.
///
/// `workspace_root` must be an absolute, existing directory. Payload paths must
/// be relative, without `..`; symlinks are followed, dangling ones included,
/// and the result must stay under the resolved root. Files need not exist.
///
/// This checks the filesystem as it is at request time (TOCTOU): a path can be
/// swapped for a symlink afterwards, so anything that later opens one of these
/// files must not rely on this check alone.
pub fn confine(req: &HookEvalRequest) -> Result<(), PathRefused> {
    let root = Path::new(&req.workspace_root);
    let root = Some(root)
        .filter(|r| r.is_absolute())
        .and_then(|r| r.canonicalize().ok())
        .filter(|r| r.is_dir())
        .ok_or_else(|| {
            PathRefused("workspace_root must be an absolute existing directory".into())
        })?;
    let refused = |field: &str, why: &str| PathRefused(format!("{field}: {why}"));

    match &req.payload {
        Payload::FileWrite { path, .. } => {
            check(&root, path).map_err(|why| refused("payload.path", why))
        }
        Payload::Git { staged } => staged.iter().enumerate().try_for_each(|(i, file)| {
            check(&root, &file.path)
                .map_err(|why| refused(&format!("payload.staged[{i}].path"), why))
        }),
        // Arguments are opaque: each tool has its own schema, so a string in
        // them cannot be told apart from a path, and guessing would both refuse
        // legitimate calls and suggest a confinement we cannot give. Rules
        // judge tool calls instead.
        Payload::ToolCall { .. } => Ok(()),
    }
}

/// `root` is canonical.
fn check(root: &Path, path: &str) -> Result<(), &'static str> {
    if path.len() > MAX_PATH_BYTES {
        return Err("too long");
    }
    if path.contains('\0') {
        return Err("contains NUL");
    }
    let mut names = false;
    for part in Path::new(path).components() {
        match part {
            Component::Normal(_) => names = true,
            Component::CurDir => {}
            Component::ParentDir => return Err("contains `..`"),
            Component::RootDir | Component::Prefix(_) => return Err("must be relative"),
        }
    }
    if !names {
        return Err("names no file");
    }
    if resolve(root, Path::new(path))?.starts_with(root) {
        Ok(())
    } else {
        Err("leads outside workspace_root")
    }
}

/// Where `path` under `root` points, following symlinks one at a time so that
/// dangling links are followed too. `canonicalize` cannot do that.
fn resolve(root: &Path, path: &Path) -> Result<PathBuf, &'static str> {
    let mut todo = parts(path);
    let mut at = root.to_path_buf();
    let mut links = 0;
    // Set once a component does not exist: nothing below it can be a link.
    let mut missing = false;
    while let Some(part) = todo.pop_front() {
        if part == ".." {
            // Only link targets get here. The kernel cannot step back out of
            // something that is not there, so neither do we.
            if missing {
                return Err("unresolvable symlink");
            }
            at.pop();
            continue;
        }
        at.push(&part);
        if missing {
            continue;
        }
        match at.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                links += 1;
                if links > MAX_LINKS {
                    return Err("too many symlinks");
                }
                let target = at.read_link().map_err(|_| "cannot be resolved")?;
                at.pop();
                if target.is_absolute() {
                    at = PathBuf::from("/");
                }
                let mut next = parts(&target);
                next.append(&mut todo);
                todo = next;
            }
            Ok(_) => {}
            // `NotADirectory`: a staged deletion below what is now a file.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                missing = true;
            }
            Err(_) => return Err("cannot be resolved"),
        }
    }
    Ok(at)
}

/// The names and `..` steps of a path.
fn parts(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter(|c| matches!(c, Component::Normal(_) | Component::ParentDir))
        .map(|c| c.as_os_str().to_owned())
        .collect()
}
