//! A global `core.hooksPath` of our own, whose scripts chain to whatever ran
//! before.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use mcli_core::{McliError, McliHome};

use super::{at, failed, read, Account, Change, State, Surface};

/// Every hook git looks for in `core.hooksPath`: ours must pass each one on.
pub const HOOKS: [&str; 23] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "post-index-change",
];

pub fn hooks_dir(home: &McliHome) -> PathBuf {
    home.root().join("hooks")
}

/// Where the global config is edited before it replaces the real one.
pub(super) fn scratch(home: &McliHome) -> PathBuf {
    home.root().join("gitconfig.new")
}

pub struct Plan {
    pub previous: Option<String>,
    pub in_file: Option<String>,
}

fn run(cwd: &Path, args: &[&OsStr]) -> Result<Output, McliError> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    // Ask about the user's config, not some repository named by a caller.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"] {
        command.env_remove(name);
    }
    command
        .output()
        .map_err(|e| failed(format!("cannot run git: {e}")))
}

/// `core.hooksPath` as `git config` with `scope` reports it.
fn hooks_path(cwd: &Path, scope: &[&OsStr]) -> Result<Option<String>, McliError> {
    let mut args = vec![OsStr::new("config")];
    args.extend_from_slice(scope);
    args.extend(["--get", "core.hooksPath"].map(OsStr::new));
    let out = run(cwd, &args)?;
    match out.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_string(),
        )),
        Some(1) => Ok(None),
        _ => Err(failed(format!(
            "git config: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// The value git would use in `cwd`, `~` expanded.
pub fn effective(cwd: &Path) -> Result<Option<String>, McliError> {
    hooks_path(cwd, &[OsStr::new("--type=path")])
}

pub fn plan(account: &Account, state: &State) -> Result<Plan, McliError> {
    let ours = hooks_dir(&account.home);
    let now = effective(Path::new("/"))?;
    if now.as_deref().map(Path::new) == Some(&ours) {
        // Already installed, or interrupted after the config was written.
        return Ok(Plan {
            previous: state.previous_hooks_path.clone(),
            in_file: state.file_hooks_path.clone(),
        });
    }
    let in_file = if account.gitconfig.exists() {
        let file = [OsStr::new("--file"), account.gitconfig.as_os_str()];
        hooks_path(Path::new("/"), &file)?
    } else {
        None
    };
    Ok(Plan {
        previous: now.filter(|p| !p.is_empty()),
        in_file,
    })
}

/// Quote for `/bin/sh`.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command a hook runs for `event`.
pub fn shim(account: &Account, event: &str) -> String {
    format!(
        "{} hook --home {} {event}",
        quote(&account.exe.to_string_lossy()),
        quote(&account.home.root().to_string_lossy())
    )
}

pub fn script(account: &Account, name: &str, previous: Option<&str>) -> String {
    let next = match previous {
        Some(dir) => format!("next={}/{name}", quote(dir)),
        None => format!("next=\"$(git rev-parse --git-common-dir 2>/dev/null)/hooks/{name}\""),
    };
    let body = match name {
        "pre-commit" => format!(
            "{} || exit 1\n{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\nexit 0",
            shim(account, "git:pre-commit")
        ),
        // The commit is made: nothing here can stop it.
        "post-commit" => format!(
            "{}\n{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\nexit 0",
            shim(account, "git:post-commit")
        ),
        // Merges bypass `pre-commit`, so they are checked here.
        "pre-merge-commit" => format!(
            "{} || exit 1\n{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\nexit 0",
            shim(account, "git:pre-commit")
        ),
        // Both we and they read the ref list.
        "pre-push" => format!(
            "refs=\"$(cat; echo .)\"\nrefs=\"${{refs%.}}\"\n\
             printf '%s' \"$refs\" | {} \"$@\" || exit 1\n\
             {next}\nif [ -x \"$next\" ]; then printf '%s' \"$refs\" | \"$next\" \"$@\"; fi",
            shim(account, "git:pre-push")
        ),
        // Without a hook of theirs, do what git would have done.
        "push-to-checkout" => format!(
            "{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\n\
             git update-index -q --refresh\n\
             git diff-files --quiet && git diff-index --quiet --cached HEAD -- &&\n\
             exec git read-tree -u -m HEAD \"$1\"\nexit 1"
        ),
        // There is no default behaviour to stand in for.
        "proc-receive" => format!("{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\nexit 1"),
        _ => format!("{next}\n[ -x \"$next\" ] && exec \"$next\" \"$@\"\nexit 0"),
    };
    format!("#!/bin/sh\n# Written by `mcli bootstrap`; `mcli uninstall` removes it.\n{body}\n")
}

impl Plan {
    pub fn scripts(&self, account: &Account) -> Vec<Change> {
        let ours = hooks_dir(&account.home);
        // Chaining to ourselves would never end.
        let previous = self.previous.as_deref().filter(|p| Path::new(p) != ours);
        HOOKS
            .iter()
            .map(|name| Change {
                surface: Surface::Git,
                path: ours.join(name),
                contents: script(account, name, previous).into_bytes(),
                mode: 0o700,
            })
            .collect()
    }

    pub fn paths(&self, account: &Account) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.scripts(account).into_iter().map(|c| c.path).collect();
        paths.push(account.gitconfig.clone());
        paths
    }
}

fn set(file: &Path, value: Option<&OsStr>) -> Result<(), McliError> {
    let mut args = vec![OsStr::new("config"), OsStr::new("--file"), file.as_os_str()];
    match value {
        Some(value) => args.extend([OsStr::new("core.hooksPath"), value]),
        None => args.extend(["--unset", "core.hooksPath"].map(OsStr::new)),
    }
    let out = run(Path::new("/"), &args)?;
    if out.status.success() {
        Ok(())
    } else {
        Err(failed(format!(
            "git config: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// The global config with our `core.hooksPath`, edited by git on a copy.
pub fn gitconfig(account: &Account) -> Result<Change, McliError> {
    let copy = scratch(&account.home);
    let current = read(&account.gitconfig)?.unwrap_or_default();
    super::remove(&copy)?;
    super::replace(&copy, &current, 0o600)?;
    set(&copy, Some(hooks_dir(&account.home).as_os_str()))?;
    let contents = std::fs::read(&copy).map_err(at(&copy))?;
    super::remove(&copy)?;
    Ok(Change {
        surface: Surface::Git,
        path: account.gitconfig.clone(),
        contents,
        mode: 0o644,
    })
}

/// An include or another file may still outrank what we wrote.
pub fn verify(account: &Account) -> Result<(), McliError> {
    let now = effective(Path::new("/"))?;
    if now.as_deref().map(Path::new) == Some(&hooks_dir(&account.home)) {
        return Ok(());
    }
    Err(failed(format!(
        "core.hooksPath is still overridden, probably by an include in {}",
        account.gitconfig.display()
    ))
    .hint("git config --global --show-origin --get-all core.hooksPath"))
}

/// Take our `core.hooksPath` out of a config that has been edited since.
pub fn unset(file: &Path, before: Option<&str>, home: &McliHome) -> Result<(), McliError> {
    let now = hooks_path(Path::new("/"), &[OsStr::new("--file"), file.as_os_str()])?;
    if now.as_deref().map(Path::new) != Some(&hooks_dir(home)) {
        return Ok(());
    }
    set(file, before.map(OsStr::new))
}
