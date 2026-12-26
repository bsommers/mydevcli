//! What a checked-out repository is written in and tagged with. Its files are
//! untrusted: they can only select among packs the org configured.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use mcli_contracts::{read_limited, Targeting};
use serde_json::Value;

use crate::files::atomic_write;

const CONFIG: &str = ".mcli.yaml";
const LOCK: &str = "mcli.lock";
const MAX_DIRS: usize = 200;

const MARKERS: [(&str, &str); 10] = [
    ("Cargo.toml", "rust"),
    ("go.mod", "go"),
    ("package.json", "javascript"),
    ("tsconfig.json", "typescript"),
    ("pyproject.toml", "python"),
    ("setup.py", "python"),
    ("requirements.txt", "python"),
    ("pom.xml", "java"),
    ("build.gradle", "java"),
    ("build.gradle.kts", "kotlin"),
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Workspace {
    pub languages: BTreeSet<String>,
    pub tags: BTreeSet<String>,
}

impl Workspace {
    /// An empty targeting list does not restrict.
    pub(crate) fn selects(&self, targeting: Option<&Targeting>) -> bool {
        let meets = |wanted: &[String], have: &BTreeSet<String>| {
            wanted.is_empty() || wanted.iter().any(|w| have.contains(w))
        };
        targeting.is_none_or(|t| meets(&t.languages, &self.languages) && meets(&t.tags, &self.tags))
    }
}

fn valid_tag(tag: &str) -> bool {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    (1..=64).contains(&tag.len())
        && tag.bytes().all(ok)
        && tag.as_bytes()[0].is_ascii_alphanumeric()
}

fn tags(root: &Path) -> Vec<String> {
    let Ok(bytes) = read_limited(&root.join(CONFIG)) else {
        return Vec::new();
    };
    let Ok(config) = serde_norway::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    config["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str())
        .filter(|t| valid_tag(t))
        .map(str::to_string)
        .collect()
}

/// Looks for marker files in the root and one level below it.
pub fn detect_workspace(root: &Path) -> Workspace {
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(root) {
        dirs.extend(
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    let name = e.file_name();
                    let name = name.to_string_lossy();
                    !name.starts_with('.')
                        && !["node_modules", "vendor", "target"].contains(&name.as_ref())
                })
                .map(|e| e.path())
                .take(MAX_DIRS),
        );
    }
    let languages = MARKERS
        .iter()
        .filter(|(file, _)| dirs.iter().any(|d| d.join(file).is_file()))
        .map(|(_, language)| language.to_string())
        .collect();
    Workspace {
        languages,
        tags: tags(root).into_iter().collect(),
    }
}

#[derive(Debug)]
pub struct InitError(pub String);

impl fmt::Display for InitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InitError {}

/// Writes the stack tag and an empty `mcli.lock`, keeping files that exist. A
/// following lock-only sync fills the lock.
pub fn init_stack(root: &Path, stack: &str) -> Result<Workspace, InitError> {
    if !valid_tag(stack) {
        return Err(InitError(format!(
            "stack {stack:?}: use lower-case letters, digits, '.', '_' or '-'"
        )));
    }
    let io = |e: std::io::Error| InitError(format!("{}: {e}", root.display()));
    let config = root.join(CONFIG);
    if config.symlink_metadata().is_err() {
        atomic_write(&config, format!("tags: [\"{stack}\"]\n").as_bytes(), 0o644).map_err(io)?;
    } else if !tags(root).iter().any(|t| t == stack) {
        return Err(InitError(format!(
            "{}: exists; add {stack:?} to its `tags` list",
            config.display()
        )));
    }
    let lock = root.join(LOCK);
    if lock.symlink_metadata().is_err() {
        let empty = "{\"injected\":[],\"lock_version\":1,\"packs\":[]}\n";
        atomic_write(&lock, empty.as_bytes(), 0o644).map_err(io)?;
    }
    Ok(detect_workspace(root))
}
