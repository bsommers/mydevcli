#[path = "../support/packs.rs"]
mod support;

use mcli_packs::{FailureKind, LoadOptions, Update};
use support::*;

// 07-TC-08
#[test]
fn an_older_signed_release_is_refused() {
    let w = World::new();
    w.publish("new", &pack("org/sec", "1.2.0", "security"));
    w.publish("old", &pack("org/sec", "1.1.0", "security"));
    let first = w.sync(&w.config(vec![w.source("org/sec", "new")]));

    let old = w.config(vec![w.source("org/sec", "old")]);
    let mut options = w.options();
    options.update = Update::All;
    let second = w.store().sync(&old, &options).unwrap();
    assert_eq!(second.failures[0].kind, FailureKind::Downgrade);
    assert_eq!(second.revision, first.revision);
    assert_eq!(second.locked[0].version, "1.2.0");

    // Still refused without the old lock: the highest version seen is persisted.
    std::fs::remove_file(w.path("mcli.lock")).unwrap();
    let third = w.store().sync(&old, &w.options()).unwrap();
    assert_eq!(third.failures[0].kind, FailureKind::Downgrade);

    options.allow_downgrade = true;
    let allowed = w.store().sync(&old, &options).unwrap();
    assert!(allowed.failures.is_empty(), "{:?}", allowed.failures);
    assert_eq!(allowed.locked[0].version, "1.1.0");
    let active = w
        .store()
        .load(&w.trust(), &LoadOptions::new(now()))
        .unwrap()
        .unwrap();
    assert_eq!(active.packs()[0].manifest().version, "1.1.0");
}
