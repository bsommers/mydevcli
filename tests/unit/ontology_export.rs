//! 26-TC-01, export formats and `diff`.

use mcli_contracts::Registry;
use mcli_ontology::{diff, exporter, formats, OntologySource, RegistrySource, Relation};

fn builtin() -> mcli_ontology::ConceptGraph {
    RegistrySource::builtin("https://example.test/o/")
        .load()
        .unwrap()
        .graph
}

// 26-TC-01
#[test]
fn registry_export_is_deterministic_in_every_format() {
    for format in formats() {
        let once = exporter(format).unwrap().export(&builtin()).unwrap();
        let twice = exporter(format).unwrap().export(&builtin()).unwrap();
        assert!(once == twice, "{format}");
        assert!(once.ends_with(b"\n"));
    }
    assert!(exporter("nope")
        .unwrap_err()
        .message
        .contains("stack-1.0.0"));
}

#[test]
fn builtin_source_keeps_every_concept_and_relation() {
    let loaded = RegistrySource::builtin("https://example.test/o/")
        .load()
        .unwrap();
    let registry = Registry::builtin();
    assert_eq!(loaded.sha256, registry.revision());
    assert_eq!(loaded.graph.concepts.len(), registry.concepts().count());
    let relations: usize = registry
        .concepts()
        .map(|c| c.parents.len() + c.links.len() + c.replaced_by.iter().count())
        .sum();
    assert_eq!(loaded.graph.relations.len(), relations);
    let commit = loaded.graph.concept("dev:commit").unwrap();
    assert_eq!(
        commit.iri.as_deref(),
        registry
            .iri("dev:commit", "https://example.test/o/")
            .as_deref()
    );
}

// The plan's five kinds of change, plus relations.
#[test]
fn diff_reports_each_kind_of_change() {
    let before = builtin();
    assert!(diff(&before, &before, true).is_empty());

    let mut after = before.clone();
    after.concepts.retain(|c| c.id != "dev:report");
    after
        .relations
        .retain(|r| r.source != "dev:report" && r.target != "dev:report");
    let mut new = before.concept("dev:commit").unwrap().clone();
    new.id = "dev:brand-new".into();
    new.iri = None;
    after.concepts.push(new);
    for c in &mut after.concepts {
        match c.id.as_str() {
            "dev:commit" => c.label = "check in".into(),
            "dev:push" => c.tier = 4,
            _ => {}
        }
    }
    let scan = after
        .relations
        .iter_mut()
        .find(|r| r.source == "dev:scan" && r.predicate == "rdfs:subClassOf")
        .unwrap();
    scan.target = "dev:check".into();
    after
        .relations
        .push(Relation::new("dev:test", "uses", "dev:check"));

    let d = diff(&before, &after, false);
    assert_eq!(d.added[0].id, "dev:brand-new");
    assert_eq!(d.removed[0].id, "dev:report");
    assert_eq!(d.retiered[0].id, "dev:push");
    assert_eq!((d.retiered[0].from, d.retiered[0].to), (3, 4));
    assert_eq!(d.relabelled[0].to, "check in");
    assert_eq!(d.reparented[0].id, "dev:scan");
    assert_eq!(d.reparented[0].to, ["dev:check"]);
    assert_eq!(d.relations_added, ["dev:test uses dev:check"]);
}

#[test]
fn diff_hides_upper_tiers_unless_asked() {
    let before = builtin();
    let mut after = before.clone();
    for c in &mut after.concepts {
        if c.id == "bfo:process" {
            c.label = "happening".into();
        }
    }
    let shown = diff(&before, &after, false);
    assert!(shown.relabelled.is_empty());
    assert_eq!(shown.upper_tier_changes, 1);
    assert!(!shown.is_empty());
    assert_eq!(diff(&before, &after, true).relabelled[0].id, "bfo:process");
}
