#[path = "../support/packs.rs"]
mod support;

use std::io::Write;

use mcli_packs::{build, Bundle, VerifiedPack, VerifyError};
use support::*;

fn gz(tar: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(tar).unwrap();
    enc.finish().unwrap()
}

/// A tar with one entry whose name bytes are written unchecked.
fn entry(name: &str, kind: tar::EntryType, link: &str, data: &[u8]) -> Vec<u8> {
    let mut header = tar::Header::new_ustar();
    header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
    header.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
    header.set_entry_type(kind);
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    let mut b = tar::Builder::new(Vec::new());
    b.append(&header, data).unwrap();
    b.into_inner().unwrap()
}

/// Signed, so only the archive checks can refuse it.
fn refused(w: &World, tar: &[u8]) -> String {
    let bytes = Bundle::from_archive(gz(tar))
        .sign_as(&w.key, "org/x", "1.0.0", None)
        .unwrap()
        .to_bytes();
    match VerifiedPack::verify(&bytes, &w.trust(), now()) {
        Err(VerifyError::Archive(why)) => why,
        other => panic!("expected an archive error, got {other:?}"),
    }
}

// 07-TC-04
#[test]
fn hostile_archives_are_rejected() {
    use tar::EntryType as T;
    let w = World::new();
    for name in [
        "../evil",
        "a/../../evil",
        "/etc/evil",
        "a\\..\\evil",
        "c:/evil",
    ] {
        let why = refused(&w, &entry(name, T::Regular, "", b"x"));
        assert!(why.contains("path"), "{name}: {why}");
    }
    for kind in [T::Symlink, T::Link, T::Fifo, T::Char] {
        let why = refused(&w, &entry("link", kind, "/etc/passwd", b""));
        assert!(why.contains("type"), "{kind:?}: {why}");
    }
}

// 07-TC-04
#[test]
fn huge_expansion_is_rejected() {
    let w = World::new();
    let zeros = vec![0u8; 9 * 1024 * 1024];
    let why = refused(&w, &entry("big", tar::EntryType::Regular, "", &zeros));
    assert!(why.contains("limit"), "{why}");

    // Many files, each within the per-file limit.
    let part = vec![0u8; 7 * 1024 * 1024];
    let mut b = tar::Builder::new(Vec::new());
    for i in 0..10 {
        let mut h = tar::Header::new_ustar();
        h.set_size(part.len() as u64);
        h.set_mode(0o644);
        b.append_data(&mut h, format!("f{i}"), &part[..]).unwrap();
    }
    let why = refused(&w, &b.into_inner().unwrap());
    assert!(why.contains("limit"), "{why}");
}

// 07-TC-04
#[cfg(unix)]
#[test]
fn building_refuses_a_symlink_and_a_missing_rule_file() {
    let src = tempfile::tempdir().unwrap();
    source_tree(src.path(), &pack("org/x", "1.0.0", "domain"));
    std::os::unix::fs::symlink("/etc/passwd", src.path().join("leak")).unwrap();
    assert!(build(src.path()).is_err());
    std::fs::remove_file(src.path().join("leak")).unwrap();
    std::fs::remove_file(src.path().join("rules/0.scm")).unwrap();
    assert!(build(src.path()).is_err());
}

#[test]
fn building_twice_gives_identical_bytes() {
    let src = tempfile::tempdir().unwrap();
    source_tree(src.path(), &pack("org/x", "1.0.0", "domain"));
    let a = build(src.path()).unwrap().0.to_bytes();
    let b = build(src.path()).unwrap().0.to_bytes();
    assert_eq!(a, b);
}
