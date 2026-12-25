//! Trace: 13-TC-03 and 13-TC-05, merge, gaps and pruning.

#[path = "../support/lineage.rs"]
mod support;

use std::os::unix::fs::PermissionsExt;

use mcli_lineage::{trace, LineageGraph, ProvStore, Ref};
use serde_json::json;
use support::*;

fn ids(graph: &LineageGraph) -> Vec<&str> {
    graph.nodes.iter().map(|n| n.id.as_str()).collect()
}

fn entity_ref(name: &str) -> Ref {
    Ref::Entity(file(name))
}

#[test]
fn tc_13_03_hand_written_file_has_no_lineage() {
    let (_dir, mut store) = store();
    store
        .insert(&action("a1", &file("old"), &file("new")), &local(1))
        .unwrap();
    // Never seen, and only used by a check: neither is lineage.
    for name in ["hand", "old"] {
        let graph = trace(&store, &entity_ref(name)).unwrap();
        assert!(!graph.found, "{name}");
        assert!(graph.nodes.is_empty(), "{name}");
        assert!(graph.gaps.is_empty(), "{name}");
    }
    for r in [Ref::Path("/w/x.py".into()), Ref::Commit("abcd12".into())] {
        assert!(!trace(&store, &r).unwrap().found);
    }
}

#[test]
fn chain_reaches_rule_pack_source_and_developer() {
    let (_dir, mut store) = store();
    let mut at_commit = local(2);
    at_commit.paths = vec![(file("v3"), "/w/a.py".into())];
    at_commit.commit = Some((file("v3"), "c0ffee1".into()));
    store
        .insert(&action("a1", &file("v1"), &file("v2")), &local(1))
        .unwrap();
    store
        .insert(&action("a2", &file("v2"), &file("v3")), &at_commit)
        .unwrap();
    let graph = trace(&store, &entity_ref("v3")).unwrap();
    assert!(graph.found);
    let found = ids(&graph);
    for want in [
        &file("v1")[..],
        &file("v2"),
        "urn:mcli:activity:a1",
        "urn:mcli:activity:a2",
        RULE,
        PACK,
        SOURCE,
        SESSION,
        PERSON,
    ] {
        assert!(found.contains(&want), "{want} not in {found:?}");
    }
    assert!(graph.gaps.is_empty(), "{:?}", graph.gaps);
    assert_eq!(graph, trace(&store, &Ref::Path("/w/a.py".into())).unwrap());
    assert_eq!(
        graph,
        trace(&store, &Ref::Commit("c0ffee1".into())).unwrap()
    );
    assert_eq!(store.paths_of(&file("v3")).unwrap(), ["/w/a.py"]);
}

#[test]
fn files_sharing_a_rule_stay_unrelated() {
    let (_dir, mut store) = store();
    store
        .insert(&action("a1", &file("a0"), &file("a1")), &local(1))
        .unwrap();
    store
        .insert(&action("b1", &file("b0"), &file("b1")), &local(2))
        .unwrap();
    let graph = trace(&store, &entity_ref("a1")).unwrap();
    assert!(!ids(&graph).iter().any(|i| i.contains(":b")), "{graph:?}");
}

#[test]
fn merging_twice_changes_nothing() {
    let (_dir, mut store) = store();
    let graph = action("a1", &file("v1"), &file("v2"));
    store.insert(&graph, &local(1)).unwrap();
    let first = trace(&store, &entity_ref("v2")).unwrap();
    store.insert(&graph, &local(1)).unwrap();
    assert_eq!(first, trace(&store, &entity_ref("v2")).unwrap());
}

#[test]
fn tc_13_05_cycle_terminates() {
    let (_dir, mut store) = store();
    store
        .insert(&action("a1", &file("x"), &file("y")), &local(1))
        .unwrap();
    store
        .insert(&action("a2", &file("y"), &file("x")), &local(2))
        .unwrap();
    let graph = trace(&store, &entity_ref("x")).unwrap();
    assert!(graph.found);
    let mut unique = ids(&graph);
    unique.dedup();
    assert_eq!(unique.len(), graph.nodes.len());
}

#[test]
fn tc_13_05_missing_node_is_a_gap() {
    let (_dir, mut store) = store();
    let graph = [json!({
        "@id": file("v2"),
        "@type": "prov:Entity",
        "prov:wasGeneratedBy": id("urn:mcli:activity:lost"),
    })];
    store.insert(&graph, &local(1)).unwrap();
    let graph = trace(&store, &entity_ref("v2")).unwrap();
    assert!(graph.found);
    assert_eq!(graph.nodes.len(), 1);
    assert!(graph.gaps.iter().any(|g| g.contains("activity:lost")));
}

#[test]
fn a_long_chain_is_truncated_and_says_so() {
    let (_dir, mut store) = store();
    let graph: Vec<_> = (1..2000)
        .map(|i| {
            json!({
                "@id": file(&format!("n{i}")),
                "@type": "prov:Entity",
                "prov:wasDerivedFrom": id(&file(&format!("n{}", i - 1))),
            })
        })
        .collect();
    store.insert(&graph, &local(1)).unwrap();
    let graph = trace(&store, &entity_ref("n1999")).unwrap();
    assert!(graph.nodes.len() < 2000);
    assert!(graph.gaps.iter().any(|g| g.contains("truncated")));
}

#[test]
fn counted_losses_persist_and_appear() {
    let (dir, mut store) = store();
    store
        .insert(&action("a1", &file("v1"), &file("v2")), &local(1))
        .unwrap();
    store.note_gap(2).unwrap();
    store.note_gap(1).unwrap();
    drop(store);
    let store = ProvStore::open(&dir.path().join("lineage/lineage.db")).unwrap();
    assert_eq!(store.gap_count().unwrap(), 3);
    let graph = trace(&store, &entity_ref("v2")).unwrap();
    assert!(graph.gaps.iter().any(|g| g.starts_with("3 ")), "{graph:?}");
}

#[test]
fn pruning_is_reported_and_remembered() {
    let (_dir, mut store) = store();
    store
        .insert(&action("a1", &file("v1"), &file("v2")), &local(100))
        .unwrap();
    store
        .insert(&action("a2", &file("v2"), &file("v3")), &local(1000))
        .unwrap();
    assert_eq!(store.last_prune().unwrap(), None);
    let report = store.prune(at(500)).unwrap();
    assert!(report.nodes >= 2 && report.edges > 0, "{report:?}");
    assert_eq!(store.last_prune().unwrap(), Some(report));
    let graph = trace(&store, &entity_ref("v3")).unwrap();
    assert!(graph.found);
    assert!(graph.gaps.iter().any(|g| g.contains("pruned")));
    assert!(graph.gaps.iter().any(|g| g.contains("activity:a1")));
}

#[test]
fn store_is_private_to_its_owner() {
    let (dir, mut store) = store();
    store
        .insert(&action("a1", &file("v1"), &file("v2")), &local(1))
        .unwrap();
    let mode = |p: &str| {
        std::fs::metadata(dir.path().join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("lineage"), 0o700);
    for entry in std::fs::read_dir(dir.path().join("lineage")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert_eq!(mode(&format!("lineage/{name}")), 0o600, "{name}");
    }
    let link = dir.path().join("lineage/link.db");
    std::os::unix::fs::symlink(dir.path().join("lineage/lineage.db"), &link).unwrap();
    assert!(ProvStore::open(&link).is_err());
}
