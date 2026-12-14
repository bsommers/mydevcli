//! 13-TC-04: the exported graph is PROV-O with a context and no paths.

#[path = "../support/lineage.rs"]
mod support;

use mcli_lineage::{trace, Ref};
use serde_json::Value;
use support::*;

#[test]
fn tc_13_04_export_is_prov_o_without_paths() {
    let (_dir, mut store) = store();
    let mut with_path = local(1);
    with_path.paths = vec![(file("v2"), "/home/me/CANARY/a.py".into())];
    with_path.commit = Some((file("v2"), "c0ffee1".into()));
    store
        .insert(&action("a1", &file("v1"), &file("v2")), &with_path)
        .unwrap();
    let graph = trace(&store, &Ref::Path("/home/me/CANARY/a.py".into())).unwrap();
    let export = graph.to_jsonld();
    let text = export.to_string();
    for leak in ["CANARY", "/home", "c0ffee1", "recorded"] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }
    assert_eq!(export["@context"]["prov"], "http://www.w3.org/ns/prov#");
    assert!(export["@context"]["mcli"]
        .as_str()
        .unwrap()
        .ends_with("ns#"));
    let nodes = export["@graph"].as_array().unwrap();
    for node in nodes {
        assert!(node["@id"].is_string() && node["@type"].is_string() || node["@type"].is_array());
        for key in node.as_object().unwrap().keys() {
            assert!(
                key == "@id"
                    || key == "@type"
                    || key.starts_with("prov:")
                    || key.starts_with("mcli:"),
                "{key}"
            );
        }
    }
    let activity: &Value = nodes
        .iter()
        .find(|n| n["@id"] == "urn:mcli:activity:a1")
        .unwrap();
    assert_eq!(
        activity["prov:qualifiedAssociation"]["prov:hadPlan"]["@id"],
        RULE
    );

    // The same store gives the same bytes, and the export can be read back.
    let again = trace(&store, &Ref::Entity(file("v2"))).unwrap().to_jsonld();
    assert_eq!(text, again.to_string());
    let (_other_dir, mut other) = support::store();
    other.insert(nodes, &local(9)).unwrap();
    let copy = trace(&other, &Ref::Entity(file("v2"))).unwrap().to_jsonld();
    assert_eq!(text, copy.to_string());
}
