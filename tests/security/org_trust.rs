//! Who may sign organisation configuration (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

use mcli_packs::{
    detect_workspace, Ed25519Verifier, LoadError, LoadOptions, Role, SigningKey, SourcesConfig,
    TrustEntry, TrustRoot, VerifiedPack, Verifier, VerifyError,
};
use org::*;
use support::*;

fn entry(key: &SigningKey, roles: Vec<Role>) -> TrustEntry {
    TrustEntry {
        identity: "user@test".into(),
        issuer: None,
        key: Some(key.public_key()),
        roles,
    }
}

// 08-TC-09
#[test]
fn an_org_bundle_needs_the_org_role() {
    let w = World::new();
    let admin = SigningKey::generate().unwrap();
    // `w.key` is in the system file too, but for packs only (the default).
    let text = system_text(&w, &admin.public_key(), "[org]", "")
        + &format!(
            "  - identity: team@test\n    key: \"{}\"\n",
            w.key.public_key()
        );
    install(&w, &text);
    let system = load_system(&w).unwrap().unwrap();

    system.verify(&fresh(&admin, "1.0.0"), now()).unwrap();
    let error = system
        .verify(&fresh(&w.key, "1.0.0"), now())
        .unwrap_err()
        .to_string();
    assert!(error.contains("`org` role"), "{error}");
    assert!(error.contains("team@test"), "{error}");

    let stranger = SigningKey::generate().unwrap();
    let error = system
        .verify(&fresh(&stranger, "1.0.0"), now())
        .unwrap_err()
        .to_string();
    assert!(error.contains("`org` role"), "{error}");
}

// 08-TC-09: the pack paths, which only ever hold user trust.
#[test]
fn a_pack_key_never_verifies_an_org_bundle() {
    let w = World::new();
    let bytes = fresh(&w.key, "1.0.0");
    let error = VerifiedPack::verify(&bytes, &w.trust(), now()).unwrap_err();
    assert!(matches!(error, VerifyError::Role(_)), "{error}");
    assert!(error.to_string().contains("`org` role"), "{error}");
    let bundle = mcli_packs::Bundle::from_bytes(&bytes).unwrap();
    let error = Ed25519Verifier { now: now() }
        .verify(&bundle, &w.trust())
        .unwrap_err();
    assert!(matches!(error, VerifyError::Role(_)), "{error}");

    w.put("repo", NAME, "1.0.0", &bytes);
    let report = w.sync(&w.config(vec![w.source(NAME, "repo")]));
    assert_eq!(report.failures.len(), 1);
    assert!(report.failures[0].message.contains("`org` role"));
    assert!(!report.activated);
}

/// An org bundle activated before roles existed is refused from the cache.
#[test]
fn an_already_installed_org_bundle_does_not_load_as_a_pack() {
    let w = World::new();
    let bytes = fresh(&w.key, "1.0.0");
    let digest = mcli_packs::Bundle::from_bytes(&bytes).unwrap().digest();
    let blobs = w.path("home/packs/blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let hex = digest.strip_prefix("sha256:").unwrap();
    std::fs::write(blobs.join(format!("{hex}.mcpack")), &bytes).unwrap();
    let state = serde_json::json!({"format": 1, "seen": {}, "active": [{
        "name": NAME, "version": "1.0.0", "digest": digest, "signer": "org@test",
        "source": "x", "constraint": "^1", "pin": "exact", "confirmed_at": NOW,
    }]});
    std::fs::write(w.path("home/packs/state.json"), state.to_string()).unwrap();

    let loaded = w.store().load(&w.trust(), &LoadOptions::new(now()));
    let Err(LoadError::Rejected { failures, partial }) = loaded else {
        panic!("{loaded:?}");
    };
    assert!(failures[0].message.contains("`org` role"));
    assert!(partial.packs().is_empty());
}

#[test]
fn an_org_only_key_does_not_verify_ordinary_packs() {
    let w = World::new();
    let admin = SigningKey::generate().unwrap();
    let system = system(&w, &admin, "");
    let src = tempfile::tempdir().unwrap();
    source_tree(src.path(), &pack("org/sec", "1.0.0", "security"));
    let (bundle, _) = mcli_packs::build(src.path()).unwrap();
    let bytes = bundle.sign(&admin, Some(NOW + DAY)).unwrap().to_bytes();
    let error = system.verify(&bytes, now()).unwrap_err().to_string();
    assert!(error.contains("class"), "{error}");
    let trust = TrustRoot {
        entries: vec![entry(&admin, vec![Role::Org])],
    };
    assert!(VerifiedPack::verify(&bytes, &trust, now()).is_err());
}

// 08-TC-10
#[test]
fn an_org_role_in_the_user_file_is_rejected_listed_and_verifies_nothing() {
    let w = World::new();
    w.publish("repo", &pack("org/sec", "1.0.0", "security"));
    let file = w.path("mcli-sources.yaml");
    for roles in ["[org]", "[packs, org]"] {
        write_private(
            &file,
            &format!(
                "trust:\n  - identity: user@test\n    key: \"{}\"\n    roles: {roles}\n",
                w.key.public_key()
            ),
        );
        let config = SourcesConfig::load(&file).unwrap();
        let trust = config.trust_root();
        let rejected = trust.rejected();
        assert_eq!(rejected[0].identity, "user@test");
        assert!(rejected[0].reason.contains("org.yaml"), "{rejected:?}");

        let org_bundle = fresh(&w.key, "1.0.0");
        assert!(VerifiedPack::verify(&org_bundle, &trust, now()).is_err());
        let ordinary = w.signed(&pack("org/a", "1.0.0", "domain"), None);
        let error = VerifiedPack::verify(&ordinary, &trust, now()).unwrap_err();
        assert!(matches!(error, VerifyError::Untrusted(_)), "{error}");

        let mut with_pack = config.clone();
        with_pack.packs = vec![w.source("org/sec", "repo")];
        let report = w.sync(&with_pack);
        assert!(!report.activated, "{report:?}");
        assert!(report
            .degraded
            .contains(&"trust:user@test:org-role".to_string()));
    }
}

#[test]
fn roles_default_to_packs_and_unknown_roles_are_refused() {
    let w = World::new();
    let file = w.path("mcli-sources.yaml");
    write_private(
        &file,
        &format!(
            "trust:\n  - identity: a\n    key: \"{}\"\n",
            w.key.public_key()
        ),
    );
    let config = SourcesConfig::load(&file).unwrap();
    assert_eq!(config.trust[0].roles, vec![Role::Packs]);
    write_private(&file, "trust:\n  - identity: a\n    roles: [admin]\n");
    assert!(SourcesConfig::load(&file).is_err());
    let none = TrustRoot {
        entries: vec![entry(&w.key, Vec::new())],
    };
    let bytes = w.signed(&pack("org/a", "1.0.0", "domain"), None);
    assert!(VerifiedPack::verify(&bytes, &none, now()).is_err());
}

// 08-TC-10: a repository supplies tags and nothing that is trusted.
#[test]
fn a_repo_file_cannot_add_an_org_key() {
    let w = World::new();
    let repo = w.path("checkout");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        repo.join(".mcli.yaml"),
        format!(
            "tags: [a]\ntrust:\n  - identity: repo\n    key: \"{}\"\n    roles: [org]\n",
            w.key.public_key()
        ),
    )
    .unwrap();
    assert_eq!(detect_workspace(&repo).tags.len(), 1);
    let admin = SigningKey::generate().unwrap();
    let system = system(&w, &admin, "");
    assert!(system.verify(&fresh(&w.key, "1.0.0"), now()).is_err());
}

#[test]
fn an_org_bundle_carries_only_its_document() {
    for extra in [
        "mcp_bindings: [{server_id: a}]\n",
        "targeting: {tags: [a]}\n",
        "domains: [a]\n",
    ] {
        let src = tempfile::tempdir().unwrap();
        org_tree(src.path(), NAME, "1.0.0", extra);
        let error = mcli_packs::build(src.path()).unwrap_err().to_string();
        let field = extra.split(':').next().unwrap();
        assert!(error.contains(field), "{error}");
    }
    let src = tempfile::tempdir().unwrap();
    org_tree(src.path(), NAME, "1.0.0", "");
    std::fs::write(src.path().join("run.sh"), "#!/bin/sh\n").unwrap();
    let error = mcli_packs::build(src.path()).unwrap_err().to_string();
    assert!(error.contains("run.sh"), "{error}");
}
