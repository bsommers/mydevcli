//! `bootstrap` and `uninstall`: every file changed is recorded, with what it was
//! before, ahead of the change.

pub mod claude_code;
pub mod git;

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mcli_agent::fallback;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Surface {
    Git,
    ClaudeCode,
    /// Claude Code's user-scope MCP servers; chosen with `claude-code`.
    ClaudeCodeMcp,
}

impl Surface {
    fn parse(name: &str) -> Result<Self, McliError> {
        match name {
            "git" => Ok(Surface::Git),
            "claude-code" => Ok(Surface::ClaudeCode),
            _ => Err(failed(format!("unknown surface: {}", name.escape_debug()))
                .hint("choose from git, claude-code")),
        }
    }
}

/// Where this user's configuration lives.
pub struct Account {
    pub home: McliHome,
    /// The `mcli` that hooks will run.
    pub exe: PathBuf,
    pub gitconfig: PathBuf,
    pub claude_dir: PathBuf,
    /// Where Claude Code keeps user-scope MCP servers.
    pub claude_json: PathBuf,
}

impl Account {
    pub fn resolve(env: &dyn Env) -> Result<Self, McliError> {
        let set = |key| env.var(key).filter(|v| !v.is_empty()).map(PathBuf::from);
        let user = set("HOME")
            .filter(|h| h.is_absolute())
            .ok_or_else(|| McliError::new(ErrorCode::Environment, "HOME is not set"))?;
        let gitconfig = set("GIT_CONFIG_GLOBAL").unwrap_or_else(|| {
            let classic = user.join(".gitconfig");
            let xdg = set("XDG_CONFIG_HOME")
                .unwrap_or_else(|| user.join(".config"))
                .join("git/config");
            if !classic.exists() && xdg.exists() {
                xdg
            } else {
                classic
            }
        });
        let exe = std::env::current_exe().map_err(|e| failed(format!("cannot find mcli: {e}")))?;
        Ok(Self {
            home: McliHome::resolve(env)?,
            exe,
            gitconfig,
            claude_dir: set("CLAUDE_CONFIG_DIR").unwrap_or_else(|| user.join(".claude")),
            claude_json: set("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| user.clone())
                .join(".claude.json"),
        })
    }

    pub fn settings(&self) -> PathBuf {
        self.claude_dir.join("settings.json")
    }
}

/// One file to write.
pub struct Change {
    pub surface: Surface,
    pub path: PathBuf,
    pub contents: Vec<u8>,
    /// For a file that does not exist yet.
    pub mode: u32,
}

/// `install.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    /// The hooks directory git used before, which ours chains to.
    pub previous_hooks_path: Option<String>,
    /// `core.hooksPath` as the global config file itself spelled it.
    pub file_hooks_path: Option<String>,
    pub files: Vec<Tracked>,
    /// Directories we created.
    pub dirs: Vec<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Tracked {
    pub path: PathBuf,
    pub surface: Surface,
    /// `None`: the file did not exist.
    pub prior_sha256: Option<String>,
    pub backup: Option<String>,
    /// Everything we have set out to write here.
    pub written_sha256: Vec<String>,
    /// Someone else has changed it since, so the backup is not the way back.
    pub edited: bool,
}

pub(crate) fn failed(message: impl Into<String>) -> McliError {
    McliError::new(ErrorCode::Io, message)
}

pub(crate) fn at(path: &Path) -> impl Fn(std::io::Error) -> McliError + '_ {
    move |e| failed(format!("{}: {e}", path.display()))
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn read(path: &Path) -> Result<Option<Vec<u8>>, McliError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(at(path)(e)),
    }
}

/// The file a path names, so that a symlinked dotfile stays a symlink and one
/// file has one record, whether or not it exists yet.
fn real(path: &Path) -> Result<PathBuf, McliError> {
    if let Ok(found) = path.canonicalize() {
        return Ok(found);
    }
    if path.is_symlink() {
        // Writing would replace the link itself.
        return Err(failed(format!(
            "{}: dangling symlink; left untouched",
            path.display()
        ))
        .hint("repair the link, then run mcli bootstrap again"));
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok(real(parent)?.join(name)),
        _ => Ok(path.to_path_buf()),
    }
}

fn temporary(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".mcli-tmp");
    name.into()
}

/// Replace `path` in one step, keeping the mode of what was there.
fn replace(path: &Path, contents: &[u8], mode: u32) -> Result<(), McliError> {
    let mode = fs::metadata(path).map_or(mode, |m| m.permissions().mode() & 0o7777);
    let temp = temporary(path);
    remove(&temp)?;
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(contents)?;
            file.set_permissions(Permissions::from_mode(mode))
        })
        .and_then(|()| fs::rename(&temp, path));
    written.map_err(|e| {
        let _ = fs::remove_file(&temp);
        at(path)(e)
    })
}

fn remove(path: &Path) -> Result<(), McliError> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(at(path)(e)),
        _ => Ok(()),
    }
}

fn state_path(home: &McliHome) -> PathBuf {
    home.root().join("install.json")
}

fn backups(home: &McliHome) -> PathBuf {
    home.root().join("backups")
}

impl State {
    /// Delete every backup that `uninstall` will never read: earlier builds kept
    /// a copy of `.claude.json`, which can hold API keys and tokens.
    fn purge_backups(&mut self, home: &McliHome) -> Result<(), McliError> {
        let needed: Vec<&str> = self
            .files
            .iter()
            .filter(|f| f.surface != Surface::ClaudeCodeMcp)
            .filter_map(|f| f.backup.as_deref())
            .collect();
        let dir = backups(home);
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(at(&dir))?;
                    if !needed.iter().any(|name| entry.file_name() == **name) {
                        remove(&entry.path())?;
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(at(&dir)(e)),
        }
        let mut changed = false;
        for file in &mut self.files {
            if file.surface == Surface::ClaudeCodeMcp {
                changed |= file.backup.take().is_some();
            }
        }
        if changed {
            self.save(home)?;
        }
        Ok(())
    }

    pub fn load(home: &McliHome) -> Result<Option<Self>, McliError> {
        let path = state_path(home);
        read(&path)?
            .map(|bytes| {
                serde_json::from_slice(&bytes)
                    .map_err(|e| failed(format!("{}: {e}", path.display())))
            })
            .transpose()
    }

    pub(crate) fn save(&self, home: &McliHome) -> Result<(), McliError> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| failed(e.to_string()))?;
        replace(&state_path(home), &json, 0o600)
    }

    /// Create the directories above `path`, noting which ones are new.
    fn create_parents(&mut self, home: &McliHome, path: &Path) -> Result<(), McliError> {
        let missing: Vec<&Path> = path
            .ancestors()
            .skip(1)
            .take_while(|a| !a.exists())
            .collect();
        for dir in missing.into_iter().rev() {
            if !self.dirs.iter().any(|d| d == dir) {
                self.dirs.push(dir.to_path_buf());
                self.save(home)?;
            }
            DirBuilder::new().mode(0o700).create(dir).map_err(at(dir))?;
        }
        Ok(())
    }

    fn apply(&mut self, home: &McliHome, change: &Change) -> Result<(), McliError> {
        let path = real(&change.path)?;
        let current = read(&path)?;
        let next = sha(&change.contents);
        let known = self.files.iter().position(|f| f.path == path);
        if current.as_deref() == Some(&change.contents[..]) && known.is_none() {
            return Ok(());
        }
        let index = match known {
            Some(index) => index,
            None => {
                let prior = current.as_deref().map(sha);
                // No copy of `.claude.json` is kept: uninstall only takes our
                // entry out of it.
                let keep = change.surface != Surface::ClaudeCodeMcp;
                let backup = match (&current, &prior) {
                    (Some(bytes), Some(hash)) if keep => {
                        let dir = backups(home);
                        DirBuilder::new()
                            .recursive(true)
                            .mode(0o700)
                            .create(&dir)
                            .map_err(at(&dir))?;
                        replace(&dir.join(hash), bytes, 0o600)?;
                        Some(hash.clone())
                    }
                    _ => None,
                };
                self.files.push(Tracked {
                    path: path.clone(),
                    surface: change.surface,
                    prior_sha256: prior,
                    backup,
                    written_sha256: Vec::new(),
                    edited: false,
                });
                self.files.len() - 1
            }
        };
        let file = &mut self.files[index];
        if let Some(hash) = current.as_deref().map(sha) {
            if file.prior_sha256.as_ref() != Some(&hash) && !file.written_sha256.contains(&hash) {
                file.edited = true;
            }
        }
        if !file.written_sha256.contains(&next) {
            file.written_sha256.push(next);
        }
        self.save(home)?;
        self.create_parents(home, &path)?;
        if current.as_deref() != Some(&change.contents[..]) {
            replace(&path, &change.contents, change.mode)?;
        }
        let meta = fs::metadata(&path).map_err(at(&path))?;
        // A script of ours that lost its executable bit is a hook git ignores.
        if change.mode & 0o100 != 0 && meta.permissions().mode() & 0o100 == 0 {
            fs::set_permissions(&path, Permissions::from_mode(change.mode)).map_err(at(&path))?;
        }
        Ok(())
    }
}

/// Wire the chosen surfaces to the agent. Everything is read and checked before
/// anything is written.
pub fn bootstrap(
    account: &Account,
    surfaces: &[String],
    dry_run: bool,
) -> Result<String, McliError> {
    let mut chosen = Vec::new();
    for name in surfaces {
        chosen.push(Surface::parse(name)?);
    }
    if chosen.is_empty() {
        chosen.push(Surface::Git);
        if account.claude_dir.is_dir() {
            chosen.push(Surface::ClaudeCode);
        }
    }
    let home = &account.home;
    let loaded = State::load(home)?;
    let installed = loaded.is_some();
    let mut state = loaded.unwrap_or_default();
    state.version = 1;
    // Before planning, so that nothing else going wrong leaves the copy behind.
    if installed && !dry_run {
        state.purge_backups(home)?;
    }

    let claude = chosen
        .contains(&Surface::ClaudeCode)
        .then(|| claude_code::plan(account, fallback::load(home).can_fail_closed()))
        .transpose()?;
    // `None` with Claude Code chosen: they have a server of their own by our name.
    let mcp = chosen
        .contains(&Surface::ClaudeCode)
        .then(|| claude_code::plan_mcp(account))
        .transpose()?;
    let kept = matches!(mcp, Some(None));
    let mcp = mcp.flatten();
    let git = chosen
        .contains(&Surface::Git)
        .then(|| git::plan(account, &state))
        .transpose()?;

    for path in claude
        .iter()
        .chain(&mcp)
        .map(|c| &c.path)
        .chain(git.iter().map(|_| &account.gitconfig))
    {
        real(path)?;
    }

    if dry_run {
        let mut out = String::new();
        let git_paths = git.iter().flat_map(|g| g.paths(account));
        for path in claude
            .iter()
            .chain(&mcp)
            .map(|c| c.path.clone())
            .chain(git_paths)
        {
            out.push_str(&format!("would write {}\n", path.display()));
        }
        return Ok(out);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home.root())
        .map_err(at(home.root()))?;
    if let Some(git) = &git {
        state.previous_hooks_path.clone_from(&git.previous);
        state.file_hooks_path.clone_from(&git.in_file);
        state.save(home)?;
        for change in git.scripts(account) {
            state.apply(home, &change)?;
        }
    }
    for change in claude.iter().chain(&mcp) {
        state.apply(home, change)?;
    }
    // Last, so git never points at a directory that is not ready.
    if git.is_some() {
        let change = git::gitconfig(account)?;
        state.apply(home, &change)?;
        git::verify(account)?;
    }
    let names: Vec<&str> = chosen
        .iter()
        .map(|s| match s {
            Surface::Git => "git",
            Surface::ClaudeCode | Surface::ClaudeCodeMcp => "claude-code",
        })
        .collect();
    let note = match kept {
        true => format!(
            "kept your MCP server named mcli in {}; ours is not registered\n",
            account.claude_json.display()
        ),
        false => String::new(),
    };
    Ok(format!(
        "installed: {}\n{note}check it with: mcli doctor\n",
        names.join(", ")
    ))
}

/// Put back what `bootstrap` changed. A file edited since keeps the edits and
/// loses only what we added.
pub fn uninstall(account: &Account, dry_run: bool) -> Result<String, McliError> {
    let home = &account.home;
    let Some(mut state) = State::load(home)? else {
        return Ok("nothing to uninstall\n".into());
    };
    if !dry_run {
        state.purge_backups(home)?;
    }
    let mut out = String::new();
    let hooks = real(&git::hooks_dir(home))?;
    // Newest first: git stops pointing at our hooks before they go.
    for file in state.files.iter().rev() {
        let path = &file.path;
        let verb = match (file.surface, &file.prior_sha256) {
            (Surface::ClaudeCodeMcp, Some(_)) => "remove our MCP server from",
            (_, Some(_)) => "restore",
            (_, None) => "remove",
        };
        if dry_run {
            out.push_str(&format!("would {verb} {}\n", path.display()));
            continue;
        }
        remove(&temporary(path))?;
        let Some(current) = read(path)? else { continue };
        let hash = sha(&current);
        if path.starts_with(&hooks) {
            remove(path)?;
        } else if Some(&hash) == file.prior_sha256.as_ref() {
        } else if file.surface == Surface::ClaudeCodeMcp {
            let untouched = !file.edited && file.written_sha256.contains(&hash);
            claude_code::strip_mcp(path)?;
            // A file we created, with nothing left in it.
            if file.prior_sha256.is_none() && read(path)?.as_deref() == Some(b"{}\n") {
                remove(path)?;
            } else if !untouched {
                out.push_str(&format!("kept your later changes to {}\n", path.display()));
            }
        } else if !file.edited && file.written_sha256.contains(&hash) {
            match &file.backup {
                Some(name) => {
                    let backup = backups(home).join(name);
                    let bytes = read(&backup)?
                        .ok_or_else(|| failed(format!("{}: missing", backup.display())))?;
                    replace(path, &bytes, 0o600)?;
                }
                None => remove(path)?,
            }
        } else {
            match file.surface {
                Surface::Git => git::unset(path, state.file_hooks_path.as_deref(), home)?,
                Surface::ClaudeCode => claude_code::strip(path)?,
                Surface::ClaudeCodeMcp => claude_code::strip_mcp(path)?,
            }
            out.push_str(&format!("kept your later changes to {}\n", path.display()));
        }
    }
    if dry_run {
        return Ok(out);
    }
    for dir in state.dirs.iter().rev() {
        // Only if empty.
        let _ = fs::remove_dir(dir);
    }
    remove(&git::scratch(home))?;
    remove(&temporary(&state_path(home)))?;
    if backups(home).exists() {
        fs::remove_dir_all(backups(home)).map_err(at(&backups(home)))?;
    }
    remove(&state_path(home))?;
    out.push_str("uninstalled\n");
    Ok(out)
}
