//! The patterns of the active packs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::SystemTime;

use mcli_packs::{LoadError, LoadOptions, SourcesConfig, Store, TrustRoot, VerifiedPack};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::render::{self, ParamSpec as Spec};
use crate::{invalid, io, paths, ErrorKind, InjectError, Plan};

pub use crate::render::ParamSpec;

const MAX_FILES: usize = 256;
const MAX_FILE: usize = 1024 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct PatternInfo {
    pub id: String,
    pub version: String,
    /// `name@version`.
    pub pack: String,
    pub provides: Vec<String>,
    pub concepts: Vec<String>,
    pub params: BTreeMap<String, Spec>,
}

#[derive(Debug, Clone)]
struct Entry {
    info: PatternInfo,
    /// Relative to the target, before substitution.
    files: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    entries: Vec<Entry>,
    /// Why something is missing or old; never silent (G6).
    pub degraded: Vec<String>,
}

impl Catalog {
    /// Reads the active packs of the mcli home, reverified against the trust
    /// configured there. Local files only.
    pub fn load(home: &Path, now: SystemTime) -> Result<Self, InjectError> {
        let mut degraded = Vec::new();
        let sources = home.join(mcli_packs::SOURCES_FILE);
        let trust = match sources.symlink_metadata() {
            Err(_) => TrustRoot::default(),
            Ok(_) => SourcesConfig::load(&sources)
                .map_err(|e| io("pack sources", e))?
                .trust_root(),
        };
        let mut options = LoadOptions::new(now);
        options.max_age = Some(mcli_packs::MAX_AGE);
        let active = match Store::new(home).load(&trust, &options) {
            Ok(active) => active,
            Err(LoadError::Rejected { partial, .. }) => Some(*partial),
            Err(e) => return Err(io("installed packs", e)),
        };
        let mut catalog = Self::default();
        if let Some(active) = active {
            degraded.extend(active.degraded.iter().cloned());
            for pack in active.packs() {
                catalog.add(pack);
            }
        }
        catalog.degraded.extend(degraded);
        catalog
            .entries
            .sort_by(|a, b| (&a.info.id, &a.info.pack).cmp(&(&b.info.id, &b.info.pack)));
        Ok(catalog)
    }

    fn add(&mut self, pack: &VerifiedPack) {
        let manifest = pack.manifest();
        let files = pack.files();
        for pattern in &manifest.patterns {
            let params = match &pattern.params {
                None => Ok(BTreeMap::new()),
                Some(path) => files
                    .get(path)
                    .ok_or_else(|| invalid("no params file"))
                    .and_then(|bytes| render::specs(bytes)),
            };
            let Ok(params) = params else {
                self.degraded
                    .push(format!("pattern:{}:invalid", pattern.id));
                continue;
            };
            let dir = format!("{}/", pattern.files.trim_end_matches('/'));
            let sources = match files.get(&pattern.files) {
                // One file keeps its own name.
                Some(bytes) => {
                    let name = pattern.files.rsplit('/').next().unwrap_or_default();
                    vec![(name.to_string(), bytes.clone())]
                }
                None => files
                    .iter()
                    .filter(|(path, _)| Some(*path) != pattern.params.as_ref())
                    .filter_map(|(path, bytes)| {
                        Some((path.strip_prefix(&dir)?.to_string(), bytes.clone()))
                    })
                    .collect(),
            };
            self.entries.push(Entry {
                info: PatternInfo {
                    id: pattern.id.clone(),
                    version: pattern.version.clone(),
                    pack: format!("{}@{}", manifest.name, manifest.version),
                    provides: pattern.provides.clone(),
                    concepts: pattern.concepts.clone(),
                    params,
                },
                files: sources,
            });
        }
    }

    pub fn list(&self) -> Vec<PatternInfo> {
        self.entries.iter().map(|e| e.info.clone()).collect()
    }

    fn entry(&self, id: &str) -> Result<&Entry, InjectError> {
        let mut found = self.entries.iter().filter(|e| e.info.id == id);
        let first = found.next().ok_or_else(|| InjectError {
            kind: ErrorKind::NotFound,
            message: format!("no installed pattern {id:?}"),
        })?;
        match found.next() {
            None => Ok(first),
            Some(other) => Err(invalid(format!(
                "pattern {id:?} is in both {} and {}",
                first.info.pack, other.info.pack
            ))),
        }
    }

    /// What injecting `pattern_id` into `target_dir` would do. `root` is the
    /// workspace; `target_dir` is relative to it, or absolute inside it.
    /// Nothing is written.
    pub fn inject(
        &self,
        pattern_id: &str,
        params: &Map<String, Value>,
        root: &Path,
        target_dir: &str,
    ) -> Result<Plan, InjectError> {
        let entry = self.entry(pattern_id)?;
        let values = render::values(&entry.info.params, params)?;
        let (root, target) = paths::confine(root, target_dir)?;
        let too_large = || invalid("the pattern is over the size limits");
        if entry.files.len() > MAX_FILES {
            return Err(too_large());
        }
        let mut total = 0;
        let mut files = BTreeMap::new();
        for (name, content) in &entry.files {
            let name = render::render(name.as_bytes(), &values, MAX_FILE)?
                .and_then(|n| String::from_utf8(n).ok())
                .ok_or_else(too_large)?;
            paths::check_relative(&name)?;
            let path = match target.is_empty() {
                true => name,
                false => format!("{target}/{name}"),
            };
            paths::check_relative(&path)?;
            let limit = MAX_FILE.min(MAX_TOTAL - total);
            let content = render::render(content, &values, limit)?.ok_or_else(too_large)?;
            total += content.len();
            if files.insert(path, content).is_some() {
                return Err(invalid("two files of the pattern get the same name"));
            }
        }
        // A file cannot also be a directory of another.
        let names: BTreeSet<&str> = files.keys().map(String::as_str).collect();
        let nested = names
            .iter()
            .any(|n| n.match_indices('/').any(|(i, _)| names.contains(&n[..i])));
        if nested {
            return Err(invalid("a file of the pattern is also a directory"));
        }
        Plan::new(
            root,
            pattern_id.to_string(),
            entry.info.version.clone(),
            entry.info.concepts.clone(),
            files.into_iter().collect(),
        )
    }
}
