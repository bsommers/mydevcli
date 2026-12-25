//! 26-TC-05 and 26-TC-06: hostile documents are refused by name; upper tiers
//! stay out of default exports.

use std::path::PathBuf;

use mcli_contracts::Registry;
use mcli_ontology::{exporter, formats, open, visible, OntologySource, RegistrySource, MAX_BYTES};
use serde_json::{json, Value};

const BASE: &str = "https://example.test/";

fn refused(format: &str, bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("in.json");
    std::fs::write(&path, bytes).unwrap();
    open(format, &path, BASE)
        .unwrap()
        .load()
        .expect_err("must be refused")
        .message
}

fn node(id: &str, tier: u8) -> Value {
    json!({"id": id, "label": id, "tier": tier, "graphId": format!("g{tier}")})
}

fn edge(id: &str, source: &str, target: &str) -> Value {
    json!({"id": id, "source": source, "target": target, "predicate": "rdfs:subClassOf"})
}

fn scene(nodes: Vec<Value>, edges: Vec<Value>) -> Value {
    let graphs: Vec<Value> = (1..=4)
        .map(|t| json!({"id": format!("g{t}"), "label": "g", "tier": t}))
        .collect();
    json!({"schemaVersion": "1.0.0", "id": "d", "title": "d",
           "graphs": graphs, "nodes": nodes, "edges": edges})
}

fn refused_scene(nodes: Vec<Value>, edges: Vec<Value>) -> String {
    refused("scene-1.0.0", scene(nodes, edges).to_string().as_bytes())
}

// 26-TC-05
#[test]
fn oversized_and_too_deep_documents_are_refused() {
    let big = vec![b' '; MAX_BYTES + 1];
    for format in formats().chain(["registry"]) {
        assert!(refused(format, &big).contains("byte limit"), "{format}");
        let deep = "[".repeat(100_000);
        let message = refused(format, format!("{{\"a\":{deep}").as_bytes());
        assert!(message.contains("depth"), "{format}: {message}");
    }
}

// 26-TC-05
#[test]
fn too_many_concepts_or_relations_are_refused() {
    let nodes: Vec<Value> = (0..10_001).map(|i| node(&format!("n{i}"), 3)).collect();
    assert!(refused_scene(nodes, vec![]).contains("10000"));
    let edges: Vec<Value> = (0..40_001)
        .map(|i| edge(&format!("e{i}"), "a", "a"))
        .collect();
    assert!(refused_scene(vec![node("a", 3)], edges).contains("40000"));
}

// 26-TC-05
#[test]
fn malformed_documents_are_refused() {
    for format in formats().chain(["registry"]) {
        for bytes in [&b""[..], b"{", b"{}", b"[1]", b"\xff\xfe", b"null"] {
            refused(format, bytes);
        }
    }
    let mut bad = scene(vec![node("a", 3)], vec![]);
    bad["nodes"][0]["tier"] = json!(7);
    assert!(refused("scene-1.0.0", bad.to_string().as_bytes()).contains("tier"));
    let mut bad = scene(vec![node("a", 3)], vec![]);
    bad["nodes"][0]["properties"] = json!({"k": {"nested": 1}});
    assert!(refused("scene-1.0.0", bad.to_string().as_bytes()).contains("\"a\""));
    let mut bad = scene(vec![node("a", 3)], vec![]);
    bad["nodes"][0]["graphId"] = json!("elsewhere");
    assert!(refused("scene-1.0.0", bad.to_string().as_bytes()).contains("elsewhere"));
}

// 26-TC-05
#[test]
fn duplicates_cycles_dangling_and_inversions_are_named() {
    let two = || vec![node("x:a", 3), node("x:b", 3)];
    let message = refused_scene(vec![node("x:dup", 3), node("x:dup", 3)], vec![]);
    assert!(message.contains("x:dup"), "{message}");
    let message = refused_scene(
        two(),
        vec![edge("e9", "x:a", "x:b"), edge("e9", "x:b", "x:a")],
    );
    assert!(message.contains("e9"), "{message}");
    let message = refused_scene(
        two(),
        vec![edge("e1", "x:a", "x:b"), edge("e2", "x:b", "x:a")],
    );
    assert!(
        message.contains("cycle") && message.contains("x:"),
        "{message}"
    );
    let message = refused_scene(two(), vec![edge("e1", "x:a", "x:gone")]);
    assert!(message.contains("x:gone"), "{message}");
    let message = refused_scene(
        vec![node("x:hi", 2), node("x:lo", 3)],
        vec![edge("e", "x:hi", "x:lo")],
    );
    assert!(message.contains("tier inversion"), "{message}");
    let message = refused_scene(
        vec![node("cloud.aws:a", 3), node("cloud.gcp:b", 3)],
        vec![edge("e", "cloud.aws:a", "cloud.gcp:b")],
    );
    assert!(message.contains("provider"), "{message}");
    let message = refused_scene(
        vec![
            node("prov:Activity", 2),
            node("prov:Entity", 2),
            node("x:both", 3),
        ],
        vec![
            edge("e1", "x:both", "prov:Activity"),
            edge("e2", "x:both", "prov:Entity"),
        ],
    );
    assert!(message.contains("x:both"), "{message}");
}

// 26-TC-05: a registry file passes the built-in registry's checks or none.
#[test]
fn registry_files_get_the_registry_checks() {
    let mut doc: Value = serde_json::to_value(Registry::builtin().document()).unwrap();
    let first = doc["concepts"][0].clone();
    doc["concepts"].as_array_mut().unwrap().push(first);
    let message = refused("registry", doc.to_string().as_bytes());
    assert!(message.contains("duplicate id"), "{message}");
}

// 26-TC-05: nothing but a regular file is read.
#[test]
fn a_directory_or_device_is_not_a_source() {
    for path in ["/", "/dev/zero"] {
        let error = open("scene-1.0.0", &PathBuf::from(path), BASE)
            .unwrap()
            .load()
            .unwrap_err();
        assert!(error.message.contains("regular file"), "{}", error.message);
    }
}

// 26-TC-06
#[test]
fn default_export_names_no_upper_tier_term() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ontology/ogv-hospitality.stack.json");
    let registry = RegistrySource::builtin(BASE).load().unwrap().graph;
    let stack = open("stack-1.0.0", &fixture, BASE)
        .unwrap()
        .load()
        .unwrap()
        .graph;
    for graph in [registry, stack] {
        let upper: Vec<_> = graph.concepts.iter().filter(|c| c.tier <= 2).collect();
        assert!(!upper.is_empty());
        let (shown, hidden) = visible(&graph);
        assert_eq!(hidden, upper.len());
        assert!(shown.concepts.iter().all(|c| c.tier >= 3));
        assert!(!shown.concepts.is_empty());
        for format in formats() {
            let bytes = exporter(format).unwrap().export(&shown).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            for c in &upper {
                for term in [Some(&c.id), c.iri.as_ref()].into_iter().flatten() {
                    assert!(!text.contains(&format!("\"{term}\"")), "{format}: {term}");
                    assert!(!text.contains(term.as_str()), "{format}: {term}");
                }
            }
            let lower = text.to_lowercase();
            for term in [
                "bfo",
                "\"cco:",
                " cco",
                "common core",
                "purl.obolibrary.org",
            ] {
                assert!(!lower.contains(term), "{format}: {term}");
            }
        }
    }
}
