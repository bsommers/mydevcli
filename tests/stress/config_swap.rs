//! 08-TC-06: many reloads while requests are running.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use mcli_agent::settings::Settings;
use mcli_core::{Env, McliHome, Mode};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::{PolicySnapshot, RulePolicy};

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

#[test]
fn a_thousand_reloads_never_show_a_mixed_revision() {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&OneVar(dir.path().into())).unwrap();
    let mut base = PolicySnapshot::default();
    for id in ["sec/a", "sec/b"] {
        base.rules.insert(
            id.into(),
            RulePolicy {
                mode: Mode::Shadow,
                ..RulePolicy::default()
            },
        );
    }
    let host = EvaluatorHost::new(Vec::new(), Arc::new(base), HostLimits::default());
    let settings = Arc::new(Settings::new(Arc::new(host), Some(&home)));
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (settings, done) = (settings.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    settings.poll();
                    let seen = settings.host().snapshot();
                    // Every document sets both rules alike.
                    assert_eq!(seen.rules["sec/a"].mode, seen.rules["sec/b"].mode);
                }
            })
        })
        .collect();
    let path = dir.path().join("config.yaml");
    let aside = dir.path().join("next.yaml");
    for n in 0..1000 {
        let mode = ["warn", "enforce"][n % 2];
        let text = format!("rules: {{sec/a: {{mode: {mode}}}, sec/b: {{mode: {mode}}}}}\n");
        std::fs::write(&aside, text).unwrap();
        std::fs::rename(&aside, &path).unwrap();
        settings.poll();
        assert!(settings.error().is_none());
    }
    done.store(true, Ordering::Relaxed);
    readers.into_iter().for_each(|r| r.join().unwrap());
    assert_eq!(
        settings.host().snapshot().rules["sec/a"].mode,
        Mode::Enforce
    );
}
