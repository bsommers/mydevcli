//! The rules in force: the pack snapshot with the local configuration on top.
//!
//! The local file is read on every request, so an edit applies to the next hook.
//! A file that cannot be used leaves the last good document in force. The
//! verified organisation layer, if any, goes under it (see [`crate::org`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use mcli_config::file::{self, LOCAL_FILE};
use mcli_config::{merge, Effective, Layer, Parsed};
use mcli_contracts::{
    Explanation, OrgMcpResponse, OrgState, Registry, RequiredPack, TelemetryBundle,
};
use mcli_core::{McliHome, Mode};
use mcli_domain::explain;
use mcli_domain::host::EvaluatorHost;
use mcli_domain::policy::PolicySnapshot;
use mcli_packs::{OrgError, VerifyError};
use semver::Version;
use serde_json::{json, Value};

use crate::org::{BundleInfo, InForce};
use crate::rules::InstalledPack;

/// What a look at the local file found, when it differs from the last look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Applied,
    Rejected,
}

/// An organisation event not yet recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrgChange {
    pub change: Change,
    /// The bundle it is about, when one verified.
    pub bundle: Option<TelemetryBundle>,
}

/// Unrecorded organisation changes kept; the oldest go first.
const MAX_CHANGES: usize = 16;

#[derive(Default)]
struct State {
    base: Arc<PolicySnapshot>,
    /// What was last read, good or not.
    seen: Option<Result<Vec<u8>, String>>,
    good: Option<Parsed>,
    error: Option<String>,
    /// A change not yet turned into an event.
    unreported: Option<Change>,
    org: InForce,
    org_changes: Vec<OrgChange>,
    /// The packs behind `base`.
    installed: Vec<InstalledPack>,
}

impl State {
    /// The layers below a repository's, lowest first.
    fn layers(&self) -> Vec<Parsed> {
        let org = self.org.layer.iter();
        org.chain(self.good.iter()).cloned().collect()
    }

    /// Required packs that are not installed, are too old, or are not signed by
    /// a `packs` key of the system file.
    fn missing(&self) -> Vec<String> {
        let met = |wanted: &RequiredPack| {
            let floor = wanted.min_version.as_deref();
            let floor = floor.and_then(|v| Version::parse(v).ok());
            self.installed.iter().any(|pack| {
                pack.name == wanted.name
                    && self.org.anchored.contains(&pack.digest)
                    && floor.as_ref().is_none_or(|floor| {
                        Version::parse(&pack.version).is_ok_and(|v| v >= *floor)
                    })
            })
        };
        let required = self.org.require_packs.iter();
        required
            .filter(|r| !met(r))
            .map(|r| r.name.clone())
            .collect()
    }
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

    /// Days lineage records are kept: 90 unless the local file says otherwise,
    /// and 0 for ever.
    pub fn retention_days(&self) -> u32 {
        let state = self.lock();
        let set = state
            .good
            .as_ref()
            .and_then(|g| g.doc.lineage_retention_days);
        set.unwrap_or(crate::lineage::DEFAULT_RETENTION_DAYS)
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
        let effective = merge(&state.base, &state.layers()).snapshot;
        if *self.host.snapshot() != effective {
            self.host.replace_snapshot(Arc::new(effective));
        }
    }

    /// The packs the base rules were made from.
    pub(crate) fn set_installed(&self, installed: Vec<InstalledPack>) {
        self.lock().installed = installed;
    }

    pub(crate) fn installed(&self) -> Vec<InstalledPack> {
        self.lock().installed.clone()
    }

    /// Puts rules and approvals in force together. `true` when a bundle not in
    /// force before now is.
    pub(crate) fn set_org(&self, next: InForce) -> bool {
        let mut state = self.lock();
        self.replace_org(&mut state, next)
    }

    fn replace_org(&self, state: &mut State, next: InForce) -> bool {
        let digest = |org: &InForce| org.bundle.as_ref().map(|b| b.digest.clone());
        let was = &state.org;
        let same = was.state == next.state
            && digest(was) == digest(&next)
            && was.error == next.error
            && was.refused == next.refused;
        let taken = next.bundle.is_some() && digest(was) != digest(&next);
        let lost = was.bundle.clone();
        let dropped = was.state != OrgState::None && next.state == OrgState::None;
        state.org = next;
        self.publish(state);
        if !same && (dropped || state.org.state != OrgState::None) {
            let (change, bundle) = match state.org.error {
                // Losing the layer altogether is never silent.
                None if dropped => {
                    tracing::warn!("the organisation layer is no longer in force");
                    (Change::Rejected, lost.map(|b| b.telemetry()))
                }
                None => (
                    Change::Applied,
                    state.org.bundle.as_ref().map(BundleInfo::telemetry),
                ),
                Some(_) => {
                    // The reason is not logged: it can quote the document.
                    tracing::warn!("the organisation configuration was rejected");
                    let now = SystemTime::now();
                    let expired = lost.filter(|b| now >= b.expires).map(|b| b.telemetry());
                    let refused = state.org.refused.clone();
                    (Change::Rejected, refused.or(expired))
                }
            };
            if state.org_changes.len() == MAX_CHANGES {
                state.org_changes.remove(0);
            }
            state.org_changes.push(OrgChange { change, bundle });
        }
        taken
    }

    /// Stops using a bundle at its expiry, between reloads too.
    pub fn expire(&self, now: SystemTime) {
        let mut state = self.lock();
        let over = |b: &BundleInfo| now >= b.expires;
        if state.org.bundle.as_ref().is_some_and(over) {
            let why = OrgError::Verify(VerifyError::Expired).to_string();
            let mut next = InForce::strict(state.org.require_packs.clone(), why);
            next.anchored = state.org.anchored.clone();
            self.replace_org(&mut state, next);
        }
    }

    /// Organisation changes no one has recorded yet.
    pub fn take_org_changes(&self) -> Vec<OrgChange> {
        std::mem::take(&mut self.lock().org_changes)
    }

    /// The approved upstream servers (`GET /v1/org/mcp`).
    pub fn org_mcp(&self, now: SystemTime) -> OrgMcpResponse {
        self.expire(now);
        let state = self.lock();
        OrgMcpResponse {
            state: state.org.state,
            servers: state.org.servers.clone(),
        }
    }

    /// Whether something the organisation asks for is not in place.
    pub fn org_degraded(&self) -> bool {
        let state = self.lock();
        state.org.error.is_some() || !state.missing().is_empty()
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
        self.expire(SystemTime::now());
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
        let (base, mut layers, mut error, org) = {
            let state = self.lock();
            let org = org_status(&state);
            (state.base.clone(), state.layers(), state.error.clone(), org)
        };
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
        let mut out = json!({
            "revision": snapshot.revision,
            "base_revision": base.revision,
            "rules": rules,
            "rejected": rejected,
            "error": error,
        });
        if let Some(org) = org {
            out["org"] = org;
        }
        out
    }

    /// One rule in force in `workspace`, `None` if there is none by that id,
    /// and what could not be taken into account.
    pub fn explain(
        &self,
        workspace: Option<&Path>,
        rule_id: &str,
    ) -> (Option<Explanation>, Vec<String>) {
        let (base, mut layers, mut degraded) = {
            let state = self.lock();
            let mut degraded = Vec::new();
            if state.error.is_some() {
                degraded.push("local-config".to_string());
            }
            if state.org.error.is_some() || !state.missing().is_empty() {
                degraded.push("org-config".to_string());
            }
            (state.base.clone(), state.layers(), degraded)
        };
        match workspace.and_then(file::repo) {
            Some(Ok(repo)) => layers.push(repo),
            Some(Err(_)) => degraded.push("repo-config".to_string()),
            None => {}
        }
        let Effective {
            snapshot, set_by, ..
        } = merge(&base, &layers);
        let explanation = snapshot.rules.get(rule_id).map(|rule| {
            let by = ["mode", "on_unavailable", "bypassable", "downgradable"]
                .iter()
                .filter_map(|field| {
                    let layer = set_by.get(&format!("rules.{rule_id}.{field}"))?;
                    let layer = json!(layer).as_str()?.to_owned();
                    Some(((*field).to_string(), layer))
                })
                .collect();
            explain::explain(rule_id, rule, by, Registry::builtin())
        });
        (explanation, degraded)
    }

    /// Sets or, with `None`, removes one local value. A value that would loosen a
    /// rule is refused and nothing is written.
    pub fn edit(&self, key: &str, value: Option<Value>) -> Result<(), String> {
        let path = self.path.as_deref().ok_or("this server has no home")?;
        let (base, org) = {
            let state = self.lock();
            (state.base.clone(), state.org.layer.clone())
        };
        let setting = value.is_some();
        file::edit(path, key, value, |candidate| {
            let layers: Vec<Parsed> = org.iter().chain([candidate]).cloned().collect();
            let refused = merge(&base, &layers).rejected;
            let about = |r: &&mcli_config::Rejection| {
                r.layer == candidate.layer
                    && (r.key == key || key.starts_with(&format!("{}.", r.key)))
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

/// What `GET /v1/config` says of the organisation; nothing without one.
fn org_status(state: &State) -> Option<Value> {
    let org = &state.org;
    if org.state == OrgState::None {
        return None;
    }
    let bundle = org.bundle.as_ref().map(|b| {
        json!({
            "name": b.name,
            "version": b.version,
            "sequence": b.sequence,
            "digest": b.digest,
            "signer": b.signer,
            "expires": crate::server::rfc3339(b.expires),
        })
    });
    Some(json!({
        "state": org.state,
        "bundle": bundle,
        "error": org.error,
        "require_packs": org.require_packs,
        "missing_packs": state.missing(),
    }))
}
