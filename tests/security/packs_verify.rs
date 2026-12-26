#[path = "../support/packs.rs"]
mod support;

use mcli_packs::{build, Bundle, SigningKey, TrustEntry, TrustRoot, VerifiedPack, VerifyError};
use support::*;

fn verify(bytes: &[u8], trust: &TrustRoot) -> Result<VerifiedPack, VerifyError> {
    VerifiedPack::verify(bytes, trust, now())
}

// 07-TC-03
#[test]
fn unsigned_wrong_signer_altered_and_expired_are_refused() {
    let w = World::new();
    let spec = pack("org/sec", "1.0.0", "security");
    let good = w.signed(&spec, Some(NOW + 60));
    let ok = verify(&good, &w.trust()).unwrap();
    assert_eq!(ok.signer().identity, "org@test");

    let src = tempfile::tempdir().unwrap();
    source_tree(src.path(), &spec);
    let unsigned = build(src.path()).unwrap().0.to_bytes();
    assert!(matches!(
        verify(&unsigned, &w.trust()),
        Err(VerifyError::Unsigned)
    ));

    let other = World::new();
    assert!(matches!(
        verify(&good, &other.trust()),
        Err(VerifyError::Untrusted(_))
    ));
    assert!(matches!(
        verify(&good, &TrustRoot { entries: vec![] }),
        Err(VerifyError::Untrusted(_))
    ));

    for at in [good.len() - 1, good.len() / 2, 20] {
        let mut altered = good.clone();
        altered[at] ^= 1;
        assert!(verify(&altered, &w.trust()).is_err(), "byte {at}");
    }

    let expired = w.signed(&spec, Some(NOW - 1));
    assert!(matches!(
        verify(&expired, &w.trust()),
        Err(VerifyError::Expired)
    ));
}

#[test]
fn a_signature_cannot_be_moved_to_another_archive() {
    let w = World::new();
    let a = Bundle::from_bytes(&w.signed(&pack("org/a", "1.0.0", "domain"), None)).unwrap();
    let mut b = Bundle::from_bytes(&w.signed(&pack("org/b", "1.0.0", "domain"), None)).unwrap();
    b.signature = a.signature;
    assert!(matches!(
        verify(&b.to_bytes(), &w.trust()),
        Err(VerifyError::Digest)
    ));
}

#[test]
fn keyless_trust_entries_never_verify_anything() {
    let w = World::new();
    let good = w.signed(&pack("org/a", "1.0.0", "domain"), None);
    let trust = TrustRoot {
        entries: vec![TrustEntry {
            identity: "ci@org".into(),
            issuer: Some("https://issuer.invalid".into()),
            key: None,
            roles: vec![mcli_packs::Role::Packs],
        }],
    };
    assert_eq!(trust.unsupported(), vec!["ci@org".to_string()]);
    let err = verify(&good, &trust).unwrap_err().to_string();
    assert!(err.contains("issuer"), "{err}");

    // An entry with both is ambiguous and is refused, not read as a key entry.
    let both = TrustRoot {
        entries: vec![TrustEntry {
            identity: "ci@org".into(),
            issuer: Some("https://issuer.invalid".into()),
            key: Some(SigningKey::generate().unwrap().public_key()),
            roles: vec![mcli_packs::Role::Packs],
        }],
    };
    assert_eq!(both.unsupported(), vec!["ci@org".to_string()]);
}

#[test]
fn a_tampered_publish_leaves_the_previous_revision_active() {
    let w = World::new();
    w.publish("repo", &pack("org/sec", "1.0.0", "security"));
    let config = w.config(vec![w.source("org/sec", "repo")]);
    let first = w.sync(&config);

    let mut bytes = w.signed(&pack("org/sec", "1.1.0", "security"), None);
    *bytes.last_mut().unwrap() ^= 1;
    w.put("repo", "org/sec", "1.1.0", &bytes);
    let mut options = w.options();
    options.update = mcli_packs::Update::All;
    let second = w.store().sync(&config, &options).unwrap();
    assert_eq!(second.failures.len(), 1);
    assert_eq!(second.revision, first.revision);
    let active = w
        .store()
        .load(&w.trust(), &mcli_packs::LoadOptions::new(now()))
        .unwrap()
        .unwrap();
    assert_eq!(active.snapshot().revision, first.revision.unwrap());
}
