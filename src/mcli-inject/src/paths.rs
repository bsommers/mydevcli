//! Which paths may be written.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::{invalid, io, InjectError};

const MAX_PATH: usize = 1024;
const MAX_NAME: usize = 255;

/// Assistant, CI and editor configuration, assistant instructions, and mcli's own:
/// what is written there can run commands, direct an assistant or loosen what
/// checks them.
const CONFIGURATION: &[&str] = &[
    ".agent",
    ".agents",
    "agents.md",
    ".circleci",
    ".claude",
    ".claude.json",
    "claude.local.md",
    "claude.md",
    ".codex",
    ".cursor",
    ".devcontainer",
    ".envrc",
    ".gemini",
    "gemini.md",
    ".githooks",
    ".github",
    ".gitlab",
    ".gitlab-ci.yml",
    ".husky",
    ".idea",
    ".mcli",
    ".mcli.yaml",
    ".mcp.json",
    ".opencode",
    ".pi",
    ".vscode",
    ".windsurf",
];

/// Folded both ways, as some file systems take `\u{17f}` for `s`.
fn configuration(name: &str) -> bool {
    let folded = name.to_uppercase().to_lowercase();
    CONFIGURATION.contains(&folded.as_str())
}

/// One name of a path that is written. All these are refused whatever their
/// case, as some file systems ignore it.
fn name_allowed(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= MAX_NAME
        && !name.chars().any(|c| c == '\\' || c.is_control())
        && !name.eq_ignore_ascii_case(".git")
        && !name.eq_ignore_ascii_case("mcli.lock")
        && !configuration(name)
}

/// Whether `root` is, or is inside, a configuration directory. A repository of
/// its own kept under one, such as a worktree, is not.
fn configuration_root(root: &Path) -> bool {
    let repository = workspace_root(root);
    let below = repository.and_then(|r| root.strip_prefix(r).ok());
    let mut names = below
        .unwrap_or(root)
        .components()
        .chain(root.components().next_back());
    names.any(|c| c.as_os_str().to_str().is_some_and(configuration))
}

/// The file system root, the home directory and what holds it are too wide to
/// write anywhere in.
pub fn too_wide(dir: &Path, user_home: Option<&Path>) -> bool {
    let home = user_home.and_then(|h| h.canonicalize().ok());
    dir.parent().is_none() || home.is_some_and(|h| h.starts_with(dir))
}

/// A relative path of allowed names separated by `/`.
pub(crate) fn check_relative(path: &str) -> Result<(), InjectError> {
    match path.len() <= MAX_PATH && path.split('/').all(name_allowed) {
        true => Ok(()),
        false => Err(invalid(format!("path {path:?} is not allowed"))),
    }
}

/// `path` with its longest existing prefix resolved.
fn resolve(path: &Path) -> Result<PathBuf, InjectError> {
    let mut at = path;
    let mut rest: Vec<OsString> = Vec::new();
    while at.symlink_metadata().is_err() {
        let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
            break;
        };
        rest.push(name.to_owned());
        at = parent;
    }
    let mut out = at
        .canonicalize()
        .map_err(|e| invalid(format!("{}: {e}", at.display())))?;
    out.extend(rest.into_iter().rev());
    Ok(out)
}

/// The canonical `root` and `target` relative to it, empty for the root itself.
pub(crate) fn confine(root: &Path, target: &str) -> Result<(PathBuf, String), InjectError> {
    let root = root
        .canonicalize()
        .map_err(|e| io("workspace root", e))
        .and_then(|r| match r.is_dir() {
            true => Ok(r),
            false => Err(invalid("the workspace root is not a directory")),
        })?;
    if configuration_root(&root) {
        return Err(invalid("the workspace root is inside configuration"));
    }
    let refused = |why: &str| invalid(format!("target directory {target:?}: {why}"));
    let wanted = Path::new(target);
    if target.is_empty() || target.len() > MAX_PATH {
        return Err(refused("empty or too long"));
    }
    if wanted.components().any(|c| c == Component::ParentDir) {
        return Err(refused("contains `..`"));
    }
    // `join` keeps an absolute path as it is.
    let full = resolve(&root.join(wanted))?;
    let inside = full
        .strip_prefix(&root)
        .map_err(|_| refused("is outside the workspace"))?;
    let mut names = Vec::new();
    for part in inside.components() {
        let name = part.as_os_str().to_str().filter(|n| name_allowed(n));
        names.push(name.ok_or_else(|| refused("is not allowed"))?);
    }
    let inside = names.join("/");
    Ok((root, inside))
}

/// The repository around `dir`, which need not exist yet: the nearest directory
/// above it holding `.git` or `mcli.lock`.
pub fn workspace_root(dir: &Path) -> Option<PathBuf> {
    let dir = resolve(dir).ok()?;
    let marked = |a: &&Path| ["mcli.lock", ".git"].iter().any(|m| a.join(m).exists());
    dir.ancestors().find(marked).map(Path::to_path_buf)
}
