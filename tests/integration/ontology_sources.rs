//! 26-TC-03: the visualizer's documents go in and out without loss.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mcli_ontology::{diff, exporter, formats, open, ConceptGraph, OntologySource, RegistrySource};
use serde_json::Value;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ontology/ogv-hospitality.stack.json")
}

fn modules(stack: &Value) -> Vec<&Value> {
    let s = &stack["stack"];
    let mut all = vec![&s["tier1Foundation"]];
    for key in ["tier2Middle", "tier3Domains", "tier4Graphs"] {
        all.extend(s[key].as_array().unwrap());
    }
    all
}

/// Every node and edge of a stack document, without its placement in modules.
fn contents(stack: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut nodes, mut edges) = (BTreeSet::new(), BTreeSet::new());
    for m in modules(stack) {
        nodes.extend(m["nodes"].as_array().unwrap().iter().map(Value::to_string));
        edges.extend(m["edges"].as_array().unwrap().iter().map(Value::to_string));
    }
    let cross = stack["stack"]["crossLayerLinks"].as_array().unwrap();
    edges.extend(cross.iter().map(Value::to_string));
    (nodes, edges)
}

fn export(format: &str, graph: &ConceptGraph) -> Vec<u8> {
    exporter(format).unwrap().export(graph).unwrap()
}

// 26-TC-03
#[test]
fn visualizer_stack_round_trips_without_loss() {
    let original: Value = serde_json::from_slice(&std::fs::read(fixture()).unwrap()).unwrap();
    let loaded = open("stack-1.0.0", &fixture(), "https://example.test/")
        .unwrap()
        .load()
        .unwrap();
    assert!(loaded.sha256.starts_with("sha256:"));
    assert_eq!(loaded.version, "stack-1.0.0");
    let out: Value = serde_json::from_slice(&export("stack-1.0.0", &loaded.graph)).unwrap();

    let (nodes, edges) = contents(&original);
    assert_eq!((nodes.len(), edges.len()), (40, 67));
    assert_eq!(contents(&out), (nodes, edges));
}

// 26-TC-03, and each format reads back what it wrote.
#[test]
fn every_format_can_be_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let base = "https://example.test/";
    let stack = open("stack-1.0.0", &fixture(), base)
        .unwrap()
        .load()
        .unwrap();
    let builtin = RegistrySource::builtin(base).load().unwrap();
    for (name, graph) in [("stack", &stack.graph), ("builtin", &builtin.graph)] {
        for format in formats() {
            let path = dir.path().join(format!("{name}.{format}.json"));
            std::fs::write(&path, export(format, graph)).unwrap();
            let back = open(format, &path, base).unwrap().load().unwrap();
            assert_eq!(back.graph.concepts.len(), graph.concepts.len(), "{format}");
            assert_eq!(
                back.graph.relations.len(),
                graph.relations.len(),
                "{format}"
            );
            let d = diff(graph, &back.graph, true);
            assert!(d.is_empty(), "{name} {format}: {d:?}");
        }
    }
}

#[test]
fn a_registry_file_is_a_source() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts/ontology/registry.json");
    let base = "https://example.test/";
    let file = open("registry", &path, base).unwrap().load().unwrap();
    let builtin = RegistrySource::builtin(base).load().unwrap();
    assert!(diff(&builtin.graph, &file.graph, true).is_empty());
    assert_eq!(file.version, builtin.version);
}

// BFO terms carry other ids in the visualizer; the IRI still matches them.
#[test]
fn diff_matches_concepts_by_iri_when_ids_differ() {
    let base = "https://example.test/";
    let builtin = RegistrySource::builtin(base).load().unwrap();
    let mut other = builtin.graph.clone();
    let rename = |id: &mut String| {
        if id == "bfo:process" {
            *id = "bfo:BFO_0000015".into();
        }
    };
    other.concepts.iter_mut().for_each(|c| rename(&mut c.id));
    for r in &mut other.relations {
        rename(&mut r.source);
        rename(&mut r.target);
    }
    let d = diff(&builtin.graph, &other, true);
    assert!(
        d.added.is_empty() && d.removed.is_empty() && d.reparented.is_empty(),
        "{d:?}"
    );
    assert_eq!(d.renamed[0].to, "bfo:BFO_0000015");
}
