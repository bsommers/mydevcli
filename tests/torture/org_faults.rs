//! A bundle that goes missing or is damaged while the daemon relies on it.
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

#[path = "../support/agent_org.rs"]
mod daemon;

use daemon::*;
use mcli_contracts::OrgState;
use mcli_core::Mode;
use mcli_packs::Bundle;

fn running() -> (Org, Daemon) {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
    (org, daemon)
}

/// Nothing granted, and what was required still is.
fn assert_strict(daemon: &Daemon) {
    assert_eq!(daemon.state(), OrgState::Strict);
    assert!(daemon.servers().is_empty());
    assert_eq!(daemon.mode(), Mode::Enforce);
    assert!(daemon.settings.org_degraded());
    assert_eq!(daemon.status()["require_packs"][0]["name"], "org/sec");
}

// 08-TC-13
#[test]
fn a_bundle_missing_or_deleted_while_required() {
    // The blob deleted, then the store's record of it.
    let forget = |org: &Org| {
        let path = org.home.root().join("packs/state.json");
        let text = std::fs::read(&path).unwrap();
        let mut state: serde_json::Value = serde_json::from_slice(&text).unwrap();
        state.as_object_mut().unwrap().remove("org");
        std::fs::write(&path, state.to_string()).unwrap();
    };
    for delete_blob in [true, false] {
        let (org, mut daemon) = running();
        match delete_blob {
            true => std::fs::remove_file(org.org_blob(&daemon)).unwrap(),
            false => forget(&org),
        }
        daemon.reload(&org);
        assert_strict(&daemon);
        assert_strict(&Daemon::start(&org));
    }
}

// 08-TC-13
#[test]
fn the_next_sync_restores_a_deleted_bundle() {
    let (org, mut daemon) = running();
    std::fs::remove_file(org.org_blob(&daemon)).unwrap();
    daemon.reload(&org);
    assert_strict(&daemon);
    assert!(org.sync().failure.is_none());
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
    assert_eq!(daemon.mode(), Mode::Warn);
}

// 08-TC-14
#[test]
fn a_damaged_release_is_never_taken_up() {
    let (org, mut daemon) = running();
    let good = org.bundle("1.0.1", &document(2, "off"), HOUR);
    let other = org.bundle("1.0.2", &document(3, "off"), HOUR);

    let mut tampered = Bundle::from_bytes(&good).unwrap();
    let middle = tampered.archive.len() / 2;
    tampered.archive[middle] ^= 1;
    let mut swapped = Bundle::from_bytes(&good).unwrap();
    swapped.signature = Bundle::from_bytes(&other).unwrap().signature;
    let truncated = good[..good.len() / 2].to_vec();

    for bytes in [tampered.to_bytes(), swapped.to_bytes(), truncated] {
        org.put("1.0.1", &bytes);
        assert!(org.sync().failure.is_some());
        daemon.reload(&org);
        assert_eq!(daemon.state(), OrgState::Ok);
        assert_eq!(daemon.servers(), ["org/s1"]);
        assert_eq!(daemon.mode(), Mode::Warn);
    }
}

// 08-TC-14
#[test]
fn a_damaged_cache_or_record_is_strict_not_looser() {
    let (org, mut daemon) = running();
    let blob = org.org_blob(&daemon);
    let bytes = std::fs::read(&blob).unwrap();
    std::fs::write(&blob, &bytes[..bytes.len() / 2]).unwrap();
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::Strict);
    assert_eq!(daemon.mode(), Mode::Enforce);

    std::fs::write(org.home.root().join("org-state.json"), "{").unwrap();
    assert!(org.sync().failure.is_none(), "the next sync repairs it");
    let daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
}
