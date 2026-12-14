//! Plan 08: the local file while the daemon runs.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use mcli_agent::settings::{Change, Settings};
use mcli_core::{Env, McliHome, Mode};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::{PolicySnapshot, RulePolicy};

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn settings() -> (tempfile::TempDir, PathBuf, Settings) {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&OneVar(dir.path().into())).unwrap();
    let mut base = PolicySnapshot::default();
    base.rules.insert(
        "sec/a".into(),
        RulePolicy {
            mode: Mode::Shadow,
            ..RulePolicy::default()
        },
    );
    let host = EvaluatorHost::new(Vec::new(), Arc::new(base), HostLimits::default());
    let path = dir.path().join("config.yaml");
    let settings = Settings::new(Arc::new(host), Some(&home));
    (dir, path, settings)
}

fn mode(settings: &Settings) -> Mode {
    settings.host().snapshot().rules["sec/a"].mode
}

const ENFORCE: &str = "rules: {sec/a: {mode: enforce}}\n";

// 08-TC-04
#[test]
fn an_invalid_empty_or_deleted_file_keeps_the_last_good_one() {
    let (_dir, path, settings) = settings();
    std::fs::write(&path, ENFORCE).unwrap();
    assert_eq!(settings.poll(), Some(Change::Applied));
    assert_eq!(mode(&settings), Mode::Enforce);

    std::fs::write(&path, "rules: {sec/a: {mode: enfo").unwrap();
    assert_eq!(settings.poll(), Some(Change::Rejected));
    assert!(settings.error().is_some());
    assert_eq!(settings.poll(), None, "reported once");
    assert_eq!(mode(&settings), Mode::Enforce);

    std::fs::write(&path, "").unwrap();
    assert_eq!(settings.poll(), None);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(settings.poll(), None);
    assert_eq!(mode(&settings), Mode::Enforce);

    std::fs::write(&path, "{}\n").unwrap();
    assert_eq!(settings.poll(), Some(Change::Applied));
    assert_eq!(mode(&settings), Mode::Shadow);
    assert!(settings.error().is_none());
}

// 08-TC-05
#[test]
fn a_save_by_rename_or_through_a_symlink_reloads_once() {
    let (dir, path, settings) = settings();
    let aside = dir.path().join("config.yaml.swp");
    std::fs::write(&aside, ENFORCE).unwrap();
    std::fs::rename(&aside, &path).unwrap();
    assert_eq!(settings.poll(), Some(Change::Applied));
    assert_eq!(settings.poll(), None);

    let target = dir.path().join("dotfiles.yaml");
    std::fs::write(&target, "{}\n").unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert_eq!(settings.poll(), Some(Change::Applied));
    assert_eq!(settings.poll(), None);
    assert_eq!(mode(&settings), Mode::Shadow);
}

#[test]
fn new_pack_rules_keep_the_local_overlay() {
    let (_dir, path, settings) = settings();
    std::fs::write(&path, ENFORCE).unwrap();
    settings.poll();
    let mut next = (*settings.base()).clone();
    next.revision = "rev-1".into();
    settings.set_base(next);
    assert_eq!(mode(&settings), Mode::Enforce);
    assert_ne!(settings.host().snapshot().revision, "rev-1");
}

// 08-TC-07, through the agent's own writer.
#[test]
fn a_loosening_edit_is_refused_and_writes_nothing() {
    let (_dir, path, settings) = settings();
    let refused = settings.edit("rules.sec/a.mode", Some("off".into()));
    assert!(refused.unwrap_err().contains("loosen"));
    assert!(settings
        .edit("rules.sec/none.mode", Some("warn".into()))
        .is_err());
    assert!(!path.exists());
    settings
        .edit("rules.sec/a.mode", Some("enforce".into()))
        .unwrap();
    assert_eq!(mode(&settings), Mode::Enforce);
    settings.edit("rules.sec/a.mode", None).unwrap();
    assert_eq!(mode(&settings), Mode::Shadow);
}
