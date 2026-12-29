//! The root-owned system file that anchors organisation trust (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

use std::os::unix::fs::symlink;
use std::path::Path;

use mcli_packs::{SigningKey, SystemOrg, SYSTEM_FILE};
use org::*;
use support::*;

fn installed() -> (World, String) {
    let w = World::new();
    let text = system_text(&w, &w.key.public_key(), "[org]", "");
    install(&w, &text);
    (w, text)
}

fn refused(w: &World, what: &str) {
    let error = load_system(w).expect_err(what).to_string();
    assert!(error.contains("org.yaml"), "{what}: {error}");
}

#[test]
fn a_well_owned_file_loads_and_an_absent_one_is_none() {
    assert_eq!(SYSTEM_FILE, "/etc/mcli/org.yaml");
    let w = World::new();
    assert!(load_system(&w).unwrap().is_none());
    let (w, _) = installed();
    let system = load_system(&w).unwrap().unwrap();
    assert_eq!(system.name(), NAME);
    assert!(system.required());
    assert!(system.min_version().is_none());
}

// 08-TC-11
#[test]
fn a_file_or_parent_others_can_write_is_not_used() {
    for path in [FILE, "etc/mcli", "etc", ""] {
        for bit in [0o020, 0o002] {
            let (w, _) = installed();
            let base = if path == FILE { 0o644 } else { 0o755 };
            chmod(&w.path(path), base | bit);
            refused(&w, &format!("{path:?} {bit:o}"));
            chmod(&w.path(path), base);
        }
    }
}

// 08-TC-11
#[test]
fn a_file_the_expected_owner_does_not_own_is_not_used() {
    let (w, _) = installed();
    let other = SystemOrg::load_from(w.dir.path(), Path::new(FILE), me() + 1);
    assert!(other.is_err());
    if me() != 0 {
        assert!(SystemOrg::load_from(w.dir.path(), Path::new(FILE), 0).is_err());
    }
}

#[test]
fn symlinks_and_special_files_are_not_followed() {
    let (w, text) = installed();
    std::fs::write(w.path("real.yaml"), &text).unwrap();
    std::fs::remove_file(w.path(FILE)).unwrap();
    symlink(w.path("real.yaml"), w.path(FILE)).unwrap();
    refused(&w, "a symlinked file");

    let (w, _) = installed();
    std::fs::rename(w.path("etc/mcli"), w.path("etc/real")).unwrap();
    symlink(w.path("etc/real"), w.path("etc/mcli")).unwrap();
    refused(&w, "a symlinked directory");

    let (w, _) = installed();
    std::fs::remove_file(w.path(FILE)).unwrap();
    std::fs::create_dir(w.path(FILE)).unwrap();
    chmod(&w.path(FILE), 0o755);
    refused(&w, "a directory");

    let (w, _) = installed();
    std::fs::remove_file(w.path(FILE)).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(w.path(FILE))
        .status()
        .unwrap();
    assert!(made.success(), "mkfifo");
    chmod(&w.path(FILE), 0o644);
    refused(&w, "a FIFO");

    let (w, _) = installed();
    assert!(
        SystemOrg::load_from(w.dir.path(), Path::new("etc/../etc/mcli/org.yaml"), me()).is_err()
    );
}

/// The file may be anything a caller pointed `mcli org trust` at.
#[test]
fn a_parse_error_says_where_and_never_what() {
    let w = World::new();
    for text in [
        "-----BEGIN PRIVATE KEY-----\nSECRETMARKER\n-----END PRIVATE KEY-----\n",
        "SECRETMARKER: 1\n",
        "bundle: SECRETMARKER\ntrust: []\n",
        "bundle: {name: \"SECRETMARKER x\", source: /x, required: true}\ntrust: []\n",
        "[SECRETMARKER\n",
    ] {
        install(&w, text);
        let error = load_system(&w).expect_err(text).to_string();
        assert!(!error.contains("SECRETMARKER"), "{error}");
    }
}

#[test]
fn parsing_is_bounded_and_strict() {
    let (w, good) = installed();
    let key = w.key.public_key();
    for (what, text) in [
        ("unknown key", format!("{good}extra: 1\n")),
        (
            "unknown bundle key",
            system_text(&w, &key, "[org]", "  allow_downgrade: true\n"),
        ),
        (
            "anchor",
            good.replace("identity: admin@test", "identity: &a admin@test"),
        ),
        ("alias", good.replace("required: true", "required: *a")),
        ("flow alias", format!("{good}x: [*a]\n")),
        ("over size", format!("{good}#{}\n", "x".repeat(70_000))),
        ("no org key", system_text(&w, &key, "[packs]", "")),
        ("bad key", system_text(&w, "ed25519:00", "[org]", "")),
        ("relative source", good.replace("source: /", "source: ./")),
        (
            "plain http source",
            good.replace("source: /", "source: http://example.com/"),
        ),
        ("bad name", good.replace("name: org/config", "name: ../x")),
        (
            "bad min_version",
            system_text(&w, &key, "[org]", "  min_version: one\n"),
        ),
        ("no required", good.replace("  required: true\n", "")),
        ("two documents", format!("{good}---\n{good}")),
        ("empty", String::new()),
    ] {
        install(&w, &text);
        refused(&w, what);
    }
    // Characters that only look like an alias are fine.
    let admin = SigningKey::generate().unwrap();
    let text =
        system_text(&w, &admin.public_key(), "[org]", "").replace("admin@test", "research&dev*1");
    install(&w, &format!("# see *the* & docs\n{text}"));
    load_system(&w).unwrap().unwrap();
}
