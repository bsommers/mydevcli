//! The rules the daemon enforces: the verified packs and the built-in checks.
//!
//! Local files only (G1); `mcli sync` is what fetches.

use std::collections::BTreeSet;
use std::time::SystemTime;

use mcli_contracts::{OnUnavailable, RequiredPack, Severity};
use mcli_core::{McliHome, Mode};
use mcli_domain::policy::{PolicySnapshot, RulePolicy};
use mcli_engine::guard;
use mcli_packs::{Active, LoadError, LoadOptions, SourcesConfig, Store, SystemOrg, TrustRoot};
use serde_json::{json, Value};

use crate::settings::Settings;

pub use mcli_packs::{MAX_AGE, SOURCES_FILE};

/// No evaluator has this id, so its rules report themselves as not checked.
const UNAVAILABLE: &str = "packs";

/// A pack behind the rules in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPack {
    pub name: String,
    pub version: String,
    pub digest: String,
}

#[derive(Debug)]
pub struct Loaded {
    pub snapshot: PolicySnapshot,
    /// Why some installed rules are missing; empty when none are.
    pub problems: Vec<String>,
    /// PROV-O of each loaded pack, and of the revision made from them.
    pub provenance: Vec<Vec<Value>>,
    /// Each loaded pack.
    pub installed: Vec<InstalledPack>,
}

/// The packs the organisation requires and the system file that vouches for
/// them: no other pack may take over their rules (ADR 0008).
#[derive(Clone, Copy, Default)]
pub(crate) struct Anchor<'a> {
    pub system: Option<&'a SystemOrg>,
    pub required: &'a [RequiredPack],
}

impl Anchor<'_> {
    /// Digests of the required packs in `active` that a system key signed,
    /// expired or not: expiry makes a pack stale, not replaceable.
    fn digests(&self, store: &Store, active: &Active, now: SystemTime) -> BTreeSet<String> {
        let Some(system) = self.system else {
            return BTreeSet::new();
        };
        let required = |name: &str| self.required.iter().any(|r| r.name == name);
        active
            .packs()
            .iter()
            .filter(|p| required(&p.manifest().name))
            .filter(|p| {
                let manifest = p.manifest();
                store.signed_by_system(system, &manifest.name, &manifest.version, p.digest(), now)
            })
            .map(|p| p.digest().to_string())
            .collect()
    }
}

/// For a reader other than the daemon: the required packs are those the daemon
/// last recorded.
pub fn load(home: &McliHome, now: SystemTime) -> Loaded {
    let system = SystemOrg::load().ok().flatten();
    let required = system.as_ref().map_or_else(Vec::new, |system| {
        crate::org::recorded_requirements(home, system)
    });
    let anchor = Anchor {
        system: system.as_ref(),
        required: &required,
    };
    load_anchored(home, now, anchor)
}

fn load_anchored(home: &McliHome, now: SystemTime, anchor: Anchor) -> Loaded {
    let mut problems = Vec::new();
    let sources = home.root().join(SOURCES_FILE);
    let trust = if sources.symlink_metadata().is_ok() {
        match SourcesConfig::load(&sources) {
            Ok(config) => config.trust_root(),
            Err(e) => {
                problems.push(e.to_string());
                TrustRoot::default()
            }
        }
    } else {
        TrustRoot::default()
    };
    let options = LoadOptions {
        now,
        max_age: Some(MAX_AGE),
    };
    let store = Store::new(home.root());
    let mut provenance = Vec::new();
    let mut digests = Vec::new();
    let mut installed = Vec::new();
    let mut taken = |active: &Active| {
        for pack in active.packs() {
            let manifest = pack.manifest();
            installed.push(InstalledPack {
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                digest: pack.digest().to_string(),
            });
            digests.push(json!({ "@id": format!(
                "urn:mcli:pack:{}@{}#{}", manifest.name, manifest.version, pack.digest()
            ) }));
            provenance.push(pack.provenance());
        }
        active.snapshot_protecting(&anchor.digests(&store, active, now))
    };
    let mut snapshot = match store.load(&trust, &options) {
        Ok(Some(active)) => taken(&active),
        Ok(None) => PolicySnapshot::default(),
        Err(LoadError::State(why)) => {
            problems.push(why);
            PolicySnapshot::default()
        }
        Err(LoadError::Rejected { failures, partial }) => {
            problems.extend(
                failures
                    .iter()
                    .map(|f| format!("pack {}: {}", f.name, f.message)),
            );
            taken(&partial)
        }
    };
    for (id, rule) in guard::builtin_rules() {
        snapshot.rules.entry(id).or_insert(rule);
    }
    // A rule that does not compile stays: its evaluator fails and its fallback applies.
    for bad in mcli_engine::validate(&snapshot) {
        tracing::warn!(rule = %bad.rule_id, "rule does not compile");
    }
    // Ties the revision an evaluation names to the packs it was made from.
    if !digests.is_empty() {
        provenance.push(vec![json!({
            "@id": format!("urn:mcli:config:{}", snapshot.revision),
            "@type": "prov:Entity",
            "prov:wasDerivedFrom": digests,
        })]);
    }
    Loaded {
        snapshot,
        problems,
        provenance,
        installed,
    }
}

/// Stands in for the missing rules, so that their absence is never silent (G6).
fn mark_incomplete(snapshot: &mut PolicySnapshot) {
    snapshot.rules.insert(
        "mcli/packs-unavailable".into(),
        RulePolicy {
            evaluator: UNAVAILABLE.into(),
            mode: Mode::Enforce,
            on_unavailable: OnUnavailable::Warn,
            severity: Severity::High,
            ..RulePolicy::default()
        },
    );
}

/// Puts the installed rules in force. A load with problems replaces nothing that
/// was loaded cleanly before; with no such snapshot it is used, and marked.
/// Returns the provenance of the rules when they change.
pub(crate) fn refresh(
    settings: &Settings,
    home: &McliHome,
    now: SystemTime,
    clean: &mut bool,
    anchor: Anchor,
) -> Vec<Vec<Value>> {
    let Loaded {
        mut snapshot,
        problems,
        provenance,
        installed,
    } = load_anchored(home, now, anchor);
    if !problems.is_empty() {
        for why in &problems {
            tracing::warn!(%why, "installed rules could not be loaded");
        }
        if *clean {
            return Vec::new();
        }
        mark_incomplete(&mut snapshot);
    } else {
        *clean = true;
    }
    settings.set_installed(installed);
    if *settings.base() == snapshot {
        return Vec::new();
    }
    settings.set_base(snapshot);
    provenance
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mcli_domain::host::{EvaluatorHost, HostLimits};

    use super::*;

    struct Only(std::ffi::OsString);

    impl mcli_core::Env for Only {
        fn var(&self, key: &str) -> Option<std::ffi::OsString> {
            (key == "MCLI_HOME").then(|| self.0.clone())
        }
    }

    fn home() -> (tempfile::TempDir, McliHome) {
        let dir = tempfile::tempdir().unwrap();
        let home = McliHome::resolve(&Only(dir.path().into())).unwrap();
        (dir, home)
    }

    fn settings() -> Settings {
        let host = EvaluatorHost::new(
            mcli_engine::evaluators(),
            Arc::new(PolicySnapshot::default()),
            HostLimits::default(),
        );
        Settings::new(Arc::new(host), None)
    }

    fn corrupt(home: &McliHome) {
        std::fs::create_dir_all(home.root().join("packs")).unwrap();
        std::fs::write(home.root().join("packs/state.json"), "{").unwrap();
    }

    #[test]
    fn nothing_installed_gives_the_built_in_checks_only() {
        let (_dir, home) = home();
        let loaded = load(&home, SystemTime::now());
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.snapshot.rules, guard::builtin_rules());
    }

    #[test]
    fn unreadable_state_at_start_is_marked() {
        let (_dir, home) = home();
        corrupt(&home);
        let (settings, mut clean) = (settings(), false);
        refresh(
            &settings,
            &home,
            SystemTime::now(),
            &mut clean,
            Anchor::default(),
        );
        assert!(!clean);
        assert!(settings.base().rules.contains_key("mcli/packs-unavailable"));
    }

    #[test]
    fn a_later_failure_keeps_the_rules_in_force() {
        let (_dir, home) = home();
        let (settings, mut clean) = (settings(), false);
        refresh(
            &settings,
            &home,
            SystemTime::now(),
            &mut clean,
            Anchor::default(),
        );
        let before = settings.base();
        corrupt(&home);
        refresh(
            &settings,
            &home,
            SystemTime::now(),
            &mut clean,
            Anchor::default(),
        );
        assert_eq!(settings.base(), before);
    }
}
