//! The installed packs and the rules in force, reread when their files change.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use mcli_config::file::{self, LOCAL_FILE};
use mcli_config::Layer;
use mcli_core::McliHome;
use mcli_domain::policy::PolicySnapshot;
use mcli_inject::{Catalog, InjectError};

/// Packs also go stale or expire with no file changing.
const MAX_AGE: Duration = Duration::from_secs(60);

pub(crate) struct Loaded {
    pub catalog: Catalog,
    /// With the machine's and the repository's configuration on top.
    pub rules: PolicySnapshot,
    pub degraded: Vec<String>,
    /// Equal when a client would be told the same things.
    pub fingerprint: String,
}

/// What is seen of one file without reading it.
type Stamp = Option<(i64, i64, u64, u64)>;

struct Cached {
    stamps: Vec<Stamp>,
    at: Instant,
    loaded: Arc<Loaded>,
}

pub(crate) struct State {
    home: McliHome,
    repo: Option<PathBuf>,
    cached: Mutex<Option<Cached>>,
}

fn stamp(path: &Path) -> Stamp {
    fs::symlink_metadata(path)
        .ok()
        .map(|m| (m.mtime(), m.mtime_nsec(), m.len(), m.ino()))
}

impl State {
    pub fn new(home: McliHome, repo: Option<PathBuf>) -> Self {
        Self {
            home,
            repo,
            cached: Mutex::new(None),
        }
    }

    fn stamps(&self) -> Vec<Stamp> {
        let root = self.home.root();
        let mut paths = vec![
            root.join("packs/state.json"),
            root.join(mcli_agent::rules::SOURCES_FILE),
            root.join(LOCAL_FILE),
        ];
        paths.extend(self.repo.as_ref().map(|r| r.join(file::REPO_FILE)));
        paths.iter().map(|p| stamp(p)).collect()
    }

    /// Blocks: it verifies signatures and compiles rules when something changed.
    pub fn load(&self) -> Result<Arc<Loaded>, InjectError> {
        let mut cached = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stamps = self.stamps();
        if let Some(c) = cached.as_ref() {
            if c.stamps == stamps && c.at.elapsed() < MAX_AGE {
                return Ok(c.loaded.clone());
            }
        }
        let loaded = Arc::new(self.read()?);
        *cached = Some(Cached {
            stamps,
            at: Instant::now(),
            loaded: loaded.clone(),
        });
        Ok(loaded)
    }

    fn read(&self) -> Result<Loaded, InjectError> {
        let now = SystemTime::now();
        let catalog = Catalog::load(self.home.root(), now)?;
        let mut degraded = catalog.degraded.clone();
        let installed = mcli_agent::rules::load(&self.home, now);
        if !installed.problems.is_empty() {
            degraded.push("packs".into());
        }
        let mut layers = Vec::new();
        let local = self.home.root().join(LOCAL_FILE);
        match file::read(&local, true) {
            Ok(None) => {}
            Ok(Some(bytes)) if bytes.is_empty() => {}
            Ok(Some(bytes)) => match mcli_config::parse(Layer::Local, &bytes) {
                Ok(parsed) => layers.push(parsed),
                Err(_) => degraded.push("config".into()),
            },
            Err(_) => degraded.push("config".into()),
        }
        match self.repo.as_deref().and_then(file::repo) {
            Some(Ok(parsed)) => layers.push(parsed),
            Some(Err(_)) => degraded.push("config:repo".into()),
            None => {}
        }
        let rules = mcli_config::merge(&installed.snapshot, &layers).snapshot;
        let patterns = serde_json::to_string(&catalog.list()).unwrap_or_default();
        let settings: Vec<String> = rules
            .rules
            .iter()
            .map(|(id, r)| {
                format!(
                    "{id} {:?} {:?} {} {}",
                    r.mode, r.on_unavailable, r.bypassable, r.downgradable
                )
            })
            .collect();
        let fingerprint = format!(
            "{patterns}\n{}\n{}\n{}",
            rules.revision,
            settings.join("\n"),
            degraded.join(",")
        );
        Ok(Loaded {
            catalog,
            rules,
            degraded,
            fingerprint,
        })
    }
}
