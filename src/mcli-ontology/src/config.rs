//! `<mcli home>/ontology.json`: the person's or organisation's choice of source
//! and viewer. It is read from the mcli home only, never from a repository.
//! What each external source was last read as is kept beside it.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use mcli_core::{ErrorCode, McliError, McliHome};
use serde::{Deserialize, Serialize};

use crate::{read, Loaded};

pub const CONFIG_FILE: &str = "ontology.json";
const SEEN_FILE: &str = "ontology-seen.json";
/// The source every installation has.
pub const BUILTIN: &str = "builtin";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
    #[serde(default = "builtin")]
    pub active: String,
    #[serde(default)]
    pub viewer: Option<ViewerConfig>,
}

fn builtin() -> String {
    BUILTIN.into()
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    pub name: String,
    pub format: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewerConfig {
    pub format: String,
    /// Program and arguments, run without a shell. `{file}` is the export and
    /// `{url}` the URL below; with neither, the export path is appended.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            active: builtin(),
            viewer: None,
        }
    }
}

/// A command from this file runs as the user, so no one else may write it.
fn owned(path: &Path) -> Result<(), McliError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display())))?;
    let me = rustix::process::geteuid().as_raw();
    if (meta.uid() != me && meta.uid() != 0) || meta.mode() & 0o022 != 0 {
        return Err(McliError::new(
            ErrorCode::Permission,
            format!("{}: writable by or owned by another user", path.display()),
        )
        .hint("make it yours alone, for example with chmod go-w"));
    }
    Ok(())
}

impl Config {
    /// The defaults if there is no file.
    pub fn load(home: &McliHome) -> Result<Self, McliError> {
        let path = home.root().join(CONFIG_FILE);
        if matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(Self::default());
        }
        owned(home.root())?;
        owned(&path)?;
        let config: Self = read::json(&read::bytes(&path)?)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
            .map_err(|why| read::invalid(&path, why))?;
        config.check().map_err(|why| read::invalid(&path, why))?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        let mut names = HashSet::from([BUILTIN]);
        for s in &self.sources {
            if !names.insert(&s.name) {
                return Err(format!("source name {:?} is taken", s.name));
            }
            // A relative path would be read from wherever mcli is run.
            if !s.path.is_absolute() {
                return Err(format!("source {:?}: path must be absolute", s.name));
            }
        }
        if !names.contains(self.active.as_str()) {
            return Err(format!("active source {:?} is not configured", self.active));
        }
        let program = self.viewer.as_ref().and_then(|v| v.command.first());
        if program.is_some_and(|p| p.contains('/') && !p.starts_with('/')) {
            return Err("viewer command: give an absolute path or a program on PATH".into());
        }
        Ok(())
    }

    pub fn source(&self, name: &str) -> Result<&SourceConfig, McliError> {
        self.sources.iter().find(|s| s.name == name).ok_or_else(|| {
            let known: Vec<&str> = std::iter::once(BUILTIN)
                .chain(self.sources.iter().map(|s| s.name.as_str()))
                .collect();
            McliError::new(
                ErrorCode::Environment,
                format!("unknown source {name:?}; configured: {}", known.join(", ")),
            )
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Seen {
    version: String,
    sha256: String,
}

/// Record what `name` was read as. Returns the `sha256` of the previous read if
/// the content has changed since.
pub fn record_seen(
    home: &McliHome,
    name: &str,
    loaded: &Loaded,
) -> Result<Option<String>, McliError> {
    home.ensure()?;
    let path = home.root().join(SEEN_FILE);
    let mut seen: BTreeMap<String, Seen> = read::bytes(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let now = Seen {
        version: loaded.version.clone(),
        sha256: loaded.sha256.clone(),
    };
    let before = seen.insert(name.into(), now).map(|s| s.sha256);
    let changed = before.clone().filter(|b| *b != loaded.sha256);
    if before.as_deref() == Some(&loaded.sha256) {
        return Ok(None);
    }
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display()));
    let next = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)
        .map_err(io)?;
    file.write_all(&serde_json::to_vec(&seen).unwrap_or_default())
        .map_err(io)?;
    std::fs::rename(&next, &path).map_err(io)?;
    Ok(changed)
}
