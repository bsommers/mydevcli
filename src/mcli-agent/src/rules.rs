//! The rules the daemon enforces: the verified packs and the built-in checks.
//!
//! Local files only (G1); `mcli sync` is what fetches.

use std::time::{Duration, SystemTime};

use mcli_contracts::{OnUnavailable, Severity};
use mcli_core::{McliHome, Mode};
use mcli_domain::policy::{PolicySnapshot, RulePolicy};
use mcli_engine::guard;
use mcli_packs::{Active, LoadError, LoadOptions, SourcesConfig, Store, TrustRoot};
use serde_json::{json, Value};

use crate::settings::Settings;

/// Trust roots and pack sources, in the mcli home and never in a repository.
pub const SOURCES_FILE: &str = "mcli-sources.yaml";

/// A pack no source has confirmed for this long is stale.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// No evaluator has this id, so its rules report themselves as not checked.
const UNAVAILABLE: &str = "packs";

#[derive(Debug)]
pub struct Loaded {
    pub snapshot: PolicySnapshot,
    /// Why some installed rules are missing; empty when none are.
    pub problems: Vec<String>,
    /// PROV-O of each loaded pack, and of the revision made from them.
    pub provenance: Vec<Vec<Value>>,
}

pub fn load(home: &McliHome, now: SystemTime) -> Loaded {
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
    let mut provenance = Vec::new();
    let mut digests = Vec::new();
    let mut taken = |active: &Active| {
        for pack in active.packs() {
            let manifest = pack.manifest();
            digests.push(json!({ "@id": format!(
                "urn:mcli:pack:{}@{}#{}", manifest.name, manifest.version, pack.digest()
            ) }));
            provenance.push(pack.provenance());
        }
        active.snapshot()
    };
    let mut snapshot = match Store::new(home.root()).load(&trust, &options) {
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
pub fn refresh(
    settings: &Settings,
    home: &McliHome,
    now: SystemTime,
    clean: &mut bool,
) -> Vec<Vec<Value>> {
    let Loaded {
        mut snapshot,
        problems,
        provenance,
    } = load(home, now);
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
        refresh(&settings, &home, SystemTime::now(), &mut clean);
        assert!(!clean);
        assert!(settings.base().rules.contains_key("mcli/packs-unavailable"));
    }

    #[test]
    fn a_later_failure_keeps_the_rules_in_force() {
        let (_dir, home) = home();
        let (settings, mut clean) = (settings(), false);
        refresh(&settings, &home, SystemTime::now(), &mut clean);
        let before = settings.base();
        corrupt(&home);
        refresh(&settings, &home, SystemTime::now(), &mut clean);
        assert_eq!(settings.base(), before);
    }
}
