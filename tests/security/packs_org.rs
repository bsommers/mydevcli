//! A pack of class `org` holds the organisation document and no rules (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

use mcli_packs::{build, VerifiedPack, VerifyError};
use support::*;

fn tree(class: &str, document: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let manifest = format!(
        "apiVersion: mcli/v1\nkind: Pack\nname: org/config\nversion: 1.0.0\nclass: {class}\n"
    );
    std::fs::write(dir.path().join("mcli-pack.yaml"), manifest).unwrap();
    if document {
        std::fs::write(dir.path().join("org-config.yaml"), "kind: OrgConfig\n").unwrap();
    }
    dir
}

/// The key here is a pack key, so this is the only step left to refuse it.
#[test]
fn an_org_pack_is_never_a_verified_pack() {
    let w = World::new();
    let (bundle, _) = build(tree("org", true).path()).unwrap();
    let bytes = bundle.sign(&w.key, None).unwrap().to_bytes();
    let error = VerifiedPack::verify(&bytes, &w.trust(), now()).unwrap_err();
    assert!(matches!(error, VerifyError::Role(_)), "{error}");
}

#[test]
fn the_document_and_the_class_go_together() {
    for (class, document) in [("org", false), ("security", true), ("domain", true)] {
        let error = build(tree(class, document).path()).unwrap_err().to_string();
        assert!(error.contains("org-config.yaml"), "{class}: {error}");
    }
}

/// A publisher that skips `build` is refused at verification too.
#[test]
fn verification_refuses_a_document_in_another_class() {
    let w = World::new();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let manifest =
        "apiVersion: mcli/v1\nkind: Pack\nname: org/config\nversion: 1.0.0\nclass: security\n";
    for (path, data) in [("mcli-pack.yaml", manifest), ("org-config.yaml", "x: 1\n")] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, path, data.as_bytes()).unwrap();
    }
    let archive = tar.into_inner().unwrap().finish().unwrap();
    let bytes = mcli_packs::Bundle::from_archive(archive)
        .sign_as(&w.key, "org/config", "1.0.0", None)
        .unwrap()
        .to_bytes();
    let error = VerifiedPack::verify(&bytes, &w.trust(), now()).unwrap_err();
    assert!(matches!(error, VerifyError::Manifest(_)), "{error}");
}
