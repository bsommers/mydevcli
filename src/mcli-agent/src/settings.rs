//! The rules in force: the pack snapshot with the local configuration on top.
//!
//! The local file is read on every request, so an edit applies to the next hook.
//! A file that cannot be used leaves the last good document in force.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mcli_config::file::{self, LOCAL_FILE};
use mcli_config::{merge, Effective, Layer, Parsed};
use mcli_core::{McliHome, Mode};
use mcli_domain::host::EvaluatorHost;
use mcli_domain::policy::PolicySnapshot;
use serde_json::{json, Value};

/// What a look at the local file found, when it differs from the last look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Applied,
    Rejected,
}

#[derive(Default)]
struct State {
    base: Arc<PolicySnapshot>,
    /// What was last read, good or not.
    seen: Option<Result<Vec<u8>, String>>,
    good: Option<Parsed>,
    error: Option<String>,
    /// A change not yet turned into an event.
    unreported: Option<Change>,
}

pub struct Settings {
    host: Arc<EvaluatorHost>,
    /// `None` for a server without a home, which has no local layer.
    path: Option<PathBuf>,
    state: Mutex<State>,
}

impl Settings {
    pub fn new(host: Arc<EvaluatorHost>, home: Option<&McliHome>) -> Self {
        let state = State {
            base: host.snapshot(),
            ..State::default()
        };
        Self {
            host,
            path: home.map(|h| h.root().join(LOCAL_FILE)),
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn host(&self) -> &Arc<EvaluatorHost> {
        &self.host
    }

    /// The rules from the packs and built-in checks, without any overlay.
    pub fn base(&self) -> Arc<PolicySnapshot> {
        Arc::clone(&self.lock().base)
    }

    pub fn set_base(&self, base: PolicySnapshot) {
        let mut state = self.lock();
        state.base = Arc::new(base);
        self.publish(&state);
    }

    fn publish(&self, state: &State) {
        let effective = merge(&state.base, state.good.as_slice()).snapshot;
        if *self.host.snapshot() != effective {
            self.host.replace_snapshot(Arc::new(effective));
        }
    }

    /// Why the local file is not in force, if it is not.
    pub fn error(&self) -> Option<String> {
        self.lock().error.clone()
    }

    /// The change no one has recorded yet, whichever call found it.
    pub fn take_change(&self) -> Option<Change> {
        self.lock().unreported.take()
    }

    /// Reads the local file and applies it if it changed. A missing or empty file
    /// (one being rewritten in place) changes nothing.
    pub fn poll(&self) -> Option<Change> {
        let path = self.path.as_deref()?;
        let mut state = self.lock();
        let read = match file::read(path, true) {
            Ok(Some(bytes)) if !bytes.is_empty() => Ok(bytes),
            Ok(_) => return None,
            Err(why) => Err(why),
        };
        if state.seen.as_ref() == Some(&read) {
            return None;
        }
        let parsed = read
            .as_deref()
            .map_err(Clone::clone)
            .and_then(|bytes| mcli_config::parse(Layer::Local, bytes));
        state.seen = Some(read);
        let change = match parsed {
            Ok(good) => {
                state.good = Some(good);
                state.error = None;
                self.publish(&state);
                Change::Applied
            }
            Err(why) => {
                tracing::warn!("the local configuration is not usable; keeping the last one");
                state.error = Some(why);
                Change::Rejected
            }
        };
        state.unreported = Some(change);
        Some(change)
    }

    /// The effective rules, for a repository too when one is named.
    pub fn effective(&self, workspace: Option<&Path>) -> Value {
        let (base, good, mut error) = {
            let state = self.lock();
            (state.base.clone(), state.good.clone(), state.error.clone())
        };
        let mut layers: Vec<Parsed> = good.into_iter().collect();
        match workspace.and_then(file::repo) {
            Some(Ok(repo)) => layers.push(repo),
            Some(Err(why)) => error = error.or(Some(format!("repository file: {why}"))),
            None => {}
        }
        let Effective {
            snapshot,
            set_by,
            rejected,
        } = merge(&base, &layers);
        let rules: serde_json::Map<String, Value> = snapshot
            .rules
            .iter()
            .map(|(id, r)| {
                let by: serde_json::Map<String, Value> =
                    ["mode", "on_unavailable", "bypassable", "downgradable"]
                        .iter()
                        .filter_map(|f| {
                            let layer = set_by.get(&format!("rules.{id}.{f}"))?;
                            Some(((*f).to_string(), json!(layer)))
                        })
                        .collect();
                let mode = match r.mode {
                    Mode::Off => "off",
                    Mode::Shadow => "shadow",
                    Mode::Warn => "warn",
                    Mode::Enforce => "enforce",
                };
                let rule = json!({
                    "mode": mode,
                    "on_unavailable": r.on_unavailable,
                    "bypassable": r.bypassable,
                    "downgradable": r.downgradable,
                    "set_by": by,
                });
                (id.clone(), rule)
            })
            .collect();
        json!({
            "revision": snapshot.revision,
            "base_revision": base.revision,
            "rules": rules,
            "rejected": rejected,
            "error": error,
        })
    }

    /// Sets or, with `None`, removes one local value. A value that would loosen a
    /// rule is refused and nothing is written.
    pub fn edit(&self, key: &str, value: Option<Value>) -> Result<(), String> {
        let path = self.path.as_deref().ok_or("this server has no home")?;
        let base = self.base();
        let setting = value.is_some();
        file::edit(path, key, value, |candidate| {
            let refused = merge(&base, std::slice::from_ref(candidate)).rejected;
            let about = |r: &&mcli_config::Rejection| {
                r.key == key || key.starts_with(&format!("{}.", r.key))
            };
            match refused.iter().find(about) {
                Some(r) if setting => Err(format!("{}: {}", r.key, r.reason)),
                _ => Ok(()),
            }
        })?;
        self.poll();
        Ok(())
    }
}
