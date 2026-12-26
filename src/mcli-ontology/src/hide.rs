//! What a default export shows: tiers 3 and 4, with no upper-tier name or IRI
//! left behind in their text (ADR 0007, G14).

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use crate::{Concept, ConceptGraph};

/// The upper tiers' ids and IRIs, plus the names of the upper ontologies.
struct Upper(Vec<String>);

impl Upper {
    fn named_in(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        let word = lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with("bfo") || w == "cco");
        word || [
            "common core",
            "commoncoreontologies",
            "basic formal ontology",
            "purl.obolibrary.org",
        ]
        .iter()
        .any(|name| lower.contains(name))
            || self.0.iter().any(|term| text.contains(term.as_str()))
    }

    fn drop_if_named(&self, field: &mut Option<String>) {
        if field.as_deref().is_some_and(|t| self.named_in(t)) {
            *field = None;
        }
    }

    fn scrub_map(&self, map: &mut Option<BTreeMap<String, Value>>) {
        if let Some(map) = map {
            map.retain(|k, v| !self.named_in(k) && !self.named_in(&v.to_string()));
        }
    }

    fn scrub(&self, c: &mut Concept) {
        if self.named_in(&c.label) {
            c.label = c.id.clone();
        }
        self.drop_if_named(&mut c.iri);
        self.drop_if_named(&mut c.description);
        self.drop_if_named(&mut c.source_ref);
        self.scrub_map(&mut c.properties);
        if let Some(constraints) = &mut c.constraints {
            constraints.retain(|t| !self.named_in(t));
        }
    }
}

/// The graph without tiers 1 and 2, and how many concepts were left out.
pub fn visible(graph: &ConceptGraph) -> (ConceptGraph, usize) {
    let (shown, hidden): (Vec<&Concept>, Vec<&Concept>) =
        graph.concepts.iter().partition(|c| c.tier >= 3);
    let upper = Upper(
        hidden
            .iter()
            // A short bare word as an id would match ordinary prose.
            .flat_map(|c| [Some(&c.id).filter(|id| id.contains(':')), c.iri.as_ref()])
            .flatten()
            .cloned()
            .collect(),
    );
    let ids: HashSet<&str> = shown.iter().map(|c| c.id.as_str()).collect();
    let used: HashSet<&str> = shown.iter().map(|c| c.group.as_str()).collect();

    let mut out = ConceptGraph {
        id: graph.id.clone(),
        title: graph.title.clone(),
        ..ConceptGraph::default()
    };
    if upper.named_in(&out.id) {
        out.id = "ontology".into();
    }
    if upper.named_in(&out.title) {
        out.title = "ontology".into();
    }
    for group in graph.groups.iter().filter(|g| used.contains(g.id.as_str())) {
        let mut group = group.clone();
        if upper.named_in(&group.label) {
            group.label = group.id.clone();
        }
        upper.drop_if_named(&mut group.domain);
        upper.drop_if_named(&mut group.description);
        out.groups.push(group);
    }
    for concept in &shown {
        let mut concept = (*concept).clone();
        upper.scrub(&mut concept);
        out.concepts.push(concept);
    }
    for relation in &graph.relations {
        if !ids.contains(relation.source.as_str()) || !ids.contains(relation.target.as_str()) {
            continue;
        }
        let mut r = relation.clone();
        if upper.named_in(&r.id) {
            r.id = format!("relation-{}", out.relations.len());
        }
        if upper.named_in(&r.predicate) {
            r.predicate = "relatedTo".into();
        }
        upper.drop_if_named(&mut r.label);
        upper.scrub_map(&mut r.metadata);
        out.relations.push(r);
    }
    (out, hidden.len())
}
