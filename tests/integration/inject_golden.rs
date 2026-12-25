//! 09-TC-02: the golden pattern, injected twice.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;

use inject::{tree, Fixture};
use mcli_inject::Action;
use sha2::{Digest, Sha256};

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn twice_gives_the_same_bytes_and_the_second_is_a_no_op() {
    let f = Fixture::new();
    let params = [("name", "orders")];
    let plan = f.inject(&params, "svc").unwrap();
    let planned: Vec<_> = plan.files.iter().map(|p| (&*p.path, p.action)).collect();
    assert_eq!(
        planned,
        [
            ("svc/README.md", Action::Create),
            ("svc/src/orders.rs", Action::Create)
        ]
    );
    assert!(!f.root.join("svc").exists(), "planning writes nothing");

    let applied = plan.apply(false, inject::allow).unwrap();
    assert!(applied.changed);
    let source = std::fs::read(f.root.join("svc/src/orders.rs")).unwrap();
    assert_eq!(
        source,
        b"// hello from orders\n// ${{ matrix.os }} {{ spaced }}\n"
    );
    assert_eq!(
        std::fs::read(f.root.join("svc/README.md")).unwrap(),
        b"# orders\n"
    );
    assert_eq!(plan.files[1].sha256, sha(&source));
    let lock: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.root.join("mcli.lock")).unwrap()).unwrap();
    assert_eq!(lock["injected"][0]["pattern_id"], "golden/service");
    assert_eq!(lock["injected"][0]["version"], "1.2.0");
    assert_eq!(lock["injected"][0]["files"][1]["path"], "svc/src/orders.rs");
    assert_eq!(lock["injected"][0]["files"][1]["sha256"], sha(&source));

    let before = tree(&f.root);
    let again = f.inject(&params, "svc").unwrap();
    assert!(again.files.iter().all(|p| p.action == Action::Unchanged));
    let applied = again.apply(false, inject::allow).unwrap();
    assert!(!applied.changed && applied.written.is_empty());
    assert_eq!(tree(&f.root), before);
}

#[test]
fn a_second_target_is_added_to_the_lock_entry() {
    let f = Fixture::new();
    for target in ["b", "a"] {
        f.inject(&[("name", "x")], target)
            .unwrap()
            .apply(false, inject::allow)
            .unwrap();
    }
    let lock: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.root.join("mcli.lock")).unwrap()).unwrap();
    assert_eq!(lock["injected"].as_array().unwrap().len(), 1);
    let paths: Vec<_> = lock["injected"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["a/README.md", "a/src/x.rs", "b/README.md", "b/src/x.rs"]
    );
}

#[test]
fn the_catalog_lists_patterns_and_their_parameters() {
    let f = Fixture::new();
    let list = f.catalog.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "golden/service");
    assert_eq!(list[0].version, "1.2.0");
    assert_eq!(list[0].pack, "acme/scaffold@1.0.0");
    assert!(list[0].params["name"].required);
    assert_eq!(list[0].params["greeting"].default.as_deref(), Some("hello"));
    assert!(f.catalog.degraded.is_empty());
}
