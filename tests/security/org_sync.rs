//! Fetching and reverifying the organisation bundle (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

use mcli_packs::{FailureKind, LoadOptions, OrgError, SigningKey, SystemOrg};
use org::*;
use support::*;

fn setup(more: &str) -> (World, SigningKey, SystemOrg) {
    let w = World::new();
    let admin = SigningKey::generate().unwrap();
    let system = system(&w, &admin, more);
    (w, admin, system)
}

fn put(w: &World, version: &str, bytes: &[u8]) {
    w.put("orgrepo", NAME, version, bytes);
}

fn installed(w: &World, system: &SystemOrg) -> String {
    w.store()
        .load_org(system, now())
        .unwrap()
        .version()
        .to_string()
}

#[test]
fn a_synced_bundle_gives_the_document_and_who_signed_it() {
    let (w, admin, system) = setup("");
    assert!(matches!(
        w.store().load_org(&system, now()),
        Err(OrgError::Missing)
    ));
    let bytes = fresh(&admin, "1.0.0");
    put(&w, "1.0.0", &bytes);
    let report = w.store().sync_org(&system, now()).unwrap();
    assert!(report.failure.is_none(), "{report:?}");
    assert_eq!(report.changed.unwrap().to, "1.0.0");

    let org = w.store().load_org(&system, now()).unwrap();
    assert_eq!(org.config(), DOCUMENT.as_bytes());
    assert_eq!(org.version().to_string(), "1.0.0");
    assert_eq!(org.signer().identity, "admin@test");
    assert_eq!(
        org.digest(),
        mcli_packs::Bundle::from_bytes(&bytes).unwrap().digest()
    );
    // The packs' state is untouched.
    let packs = w.store().load(&w.trust(), &LoadOptions::new(now()));
    assert!(packs.unwrap().is_none());

    // A pack sync keeps the organisation entry.
    w.publish("repo", &pack("org/sec", "1.0.0", "security"));
    w.sync(&w.config(vec![w.source("org/sec", "repo")]));
    assert_eq!(installed(&w, &system), "1.0.0");
}

#[test]
fn expiry_is_required_bounded_and_enforced_from_the_cache() {
    let (w, admin, system) = setup("");
    for (expires, ok) in [
        (None, false),
        (Some(NOW), false),
        (Some(NOW + 30 * DAY), true),
        (Some(NOW + 30 * DAY + 1), false),
    ] {
        let bytes = bundle(&admin, NAME, "1.0.0", expires);
        assert_eq!(system.verify(&bytes, now()).is_ok(), ok, "{expires:?}");
    }
    put(&w, "1.0.0", &fresh(&admin, "1.0.0"));
    w.store().sync_org(&system, now()).unwrap();
    let later = now() + std::time::Duration::from_secs(DAY);
    assert!(w.store().load_org(&system, later).is_err());
}

#[test]
fn older_versions_and_those_below_the_minimum_are_refused() {
    let (w, admin, system) = setup("  min_version: 1.1.0\n");
    put(&w, "1.0.0", &fresh(&admin, "1.0.0"));
    let report = w.store().sync_org(&system, now()).unwrap();
    assert_eq!(report.failure.unwrap().kind, FailureKind::Rejected);
    assert!(report.version.is_none());
    let error = system.verify(&fresh(&admin, "1.0.0"), now()).unwrap_err();
    assert!(error.to_string().contains("1.1.0"), "{error}");

    let file = w.put("orgrepo", NAME, "2.0.0", &fresh(&admin, "2.0.0"));
    w.store().sync_org(&system, now()).unwrap();
    std::fs::remove_file(file).unwrap();
    put(&w, "1.1.0", &fresh(&admin, "1.1.0"));
    let report = w.store().sync_org(&system, now()).unwrap();
    assert_eq!(report.failure.unwrap().kind, FailureKind::Downgrade);
    assert_eq!(report.version.as_deref(), Some("2.0.0"));
    assert_eq!(installed(&w, &system), "2.0.0");
}

#[test]
fn a_bad_new_release_leaves_the_installed_one() {
    let (w, admin, system) = setup("");
    put(&w, "1.0.0", &fresh(&admin, "1.0.0"));
    w.store().sync_org(&system, now()).unwrap();
    // Signed by a key the user trusts, which the system file does not.
    put(&w, "1.1.0", &fresh(&w.key, "1.1.0"));
    let report = w.store().sync_org(&system, now()).unwrap();
    assert_eq!(report.failure.unwrap().kind, FailureKind::Rejected);
    assert_eq!(installed(&w, &system), "1.0.0");

    // Another pack under the organisation's file name.
    put(
        &w,
        "1.2.0",
        &bundle(&admin, "org/other", "1.2.0", Some(NOW + DAY)),
    );
    let report = w.store().sync_org(&system, now()).unwrap();
    assert_eq!(report.failure.unwrap().kind, FailureKind::Rejected);
    assert_eq!(installed(&w, &system), "1.0.0");
}

#[test]
fn an_unreachable_source_and_a_tampered_cache() {
    let (w, admin, system) = setup("");
    let report = w.store().sync_org(&system, now()).unwrap();
    assert_eq!(report.failure.unwrap().kind, FailureKind::Disconnected);

    put(&w, "1.0.0", &fresh(&admin, "1.0.0"));
    w.store().sync_org(&system, now()).unwrap();
    let digest = w
        .store()
        .load_org(&system, now())
        .unwrap()
        .digest()
        .to_string();
    let hex = digest.strip_prefix("sha256:").unwrap();
    let blob = w.path(&format!("home/packs/blobs/{hex}.mcpack"));
    std::fs::write(blob, fresh(&w.key, "1.0.0")).unwrap();
    assert!(w.store().load_org(&system, now()).is_err());
}
