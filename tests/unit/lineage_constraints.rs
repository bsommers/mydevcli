//! 13-TC-08: what the store refuses, and that it refuses the whole insert.

#[path = "../support/lineage.rs"]
mod support;

use mcli_lineage::{trace, LineageError, ProvStore, Ref};
use serde_json::{json, Value};
use support::*;

fn good() -> Value {
    json!({
        "@id": file("out"),
        "@type": "prov:Entity",
        "prov:wasGeneratedBy": id("urn:mcli:activity:a"),
    })
}

fn refused(store: &mut ProvStore, graph: &[Value]) {
    let error = store.insert(graph, &local(1)).unwrap_err();
    assert!(matches!(error, LineageError::Invalid(_)), "{error}");
    let found = trace(store, &Ref::Entity(file("out"))).unwrap().found;
    assert!(!found, "part of a refused insert was kept: {graph:?}");
}

#[test]
fn tc_13_08_entity_and_activity_at_once_is_refused() {
    let (_dir, mut store) = store();
    let both = "urn:mcli:activity:both";
    refused(
        &mut store,
        &[
            good(),
            entity(both),
            json!({ "@id": both, "@type": "prov:Activity" }),
        ],
    );
    refused(
        &mut store,
        &[
            good(),
            json!({ "@id": both, "@type": ["prov:Entity", "prov:Activity"] }),
        ],
    );
    // Implied by use: what generated something is an activity.
    refused(&mut store, &[good(), entity("urn:mcli:activity:a")]);
}

#[test]
fn tc_13_08_holds_across_inserts() {
    let (_dir, mut store) = store();
    store
        .insert(&[entity("urn:mcli:activity:a")], &local(1))
        .unwrap();
    refused(&mut store, &[good()]);
}

#[test]
fn ids_that_could_carry_paths_or_content_are_refused() {
    let (_dir, mut store) = store();
    for bad in [
        "/home/me/secret.py",
        "file:///home/me/secret.py",
        "source:file:///home/me/std.md",
        "source:/home/me/std.md",
        "urn:mcli:file:src/main.rs",
        "urn:mcli:file:sha256:abc",
        "urn:mcli:x y",
        "urn:",
    ] {
        refused(&mut store, &[good(), entity(bad)]);
    }
    let long = format!("urn:mcli:x:{}", "a".repeat(5000));
    refused(&mut store, &[good(), entity(&long)]);
}

#[test]
fn literals_are_shaped_and_bounded() {
    let (_dir, mut store) = store();
    for (key, value) in [
        ("prov:startedAtTime", json!("rm -rf /")),
        ("mcli:concept", json!(["a prompt with spaces"])),
        ("mcli:outcome", json!("x".repeat(100))),
        ("prov:used", json!(["not-a-reference"])),
    ] {
        let mut node = json!({ "@id": "urn:mcli:activity:a", "@type": "prov:Activity" });
        node[key] = value;
        refused(&mut store, &[good(), node]);
    }
    let many: Vec<Value> = (0..20_000)
        .map(|i| entity(&format!("urn:mcli:x:{i}")))
        .chain([good()])
        .collect();
    refused(&mut store, &many);
    let mut local = local(1);
    local.commit = Some((file("out"), "not hex".into()));
    assert!(store.insert(&[good()], &local).is_err());
}

#[test]
fn unknown_keys_are_not_stored() {
    let (dir, mut store) = store();
    let mut node = good();
    node["prov:value"] = json!("CANARY-content");
    node["mcli:prompt"] = json!("CANARY-prompt");
    store.insert(&[node], &local(1)).unwrap();
    drop(store);
    for entry in std::fs::read_dir(dir.path().join("lineage")).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"CANARY"));
    }
}
