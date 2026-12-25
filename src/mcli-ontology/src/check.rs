//! The registry's rules (ADR 0007), for a graph that did not come from a
//! registry file: unique ids and IRIs, no dangling relation, no hierarchy
//! cycle or tier inversion, providers kept apart, and nothing that is both a
//! PROV activity and a PROV entity.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::{ConceptGraph, MAX_CONCEPTS, MAX_RELATIONS, SUBCLASS, SUBPROPERTY, TYPE};

const PROV: &str = "http://www.w3.org/ns/prov#";
const KINDS: [&str; 6] = [
    "class", "property", "shape", "instance", "event", "subgraph",
];

/// An id as it appears in a message: quoted, escaped and bounded.
fn name(id: &str) -> String {
    format!("{:?}", id.chars().take(120).collect::<String>())
}

fn provider(id: &str) -> Option<&str> {
    let module = id.split(':').next()?;
    module.starts_with("cloud.").then_some(module)
}

fn counted(count: usize, limit: usize, what: &str) -> Result<(), String> {
    if count > limit {
        return Err(format!("{count} {what}; the limit is {limit}"));
    }
    Ok(())
}

pub(crate) fn check(graph: &ConceptGraph) -> Result<(), String> {
    counted(graph.concepts.len(), MAX_CONCEPTS, "concepts")?;
    counted(graph.relations.len(), MAX_RELATIONS, "relations")?;
    counted(graph.groups.len(), MAX_CONCEPTS, "groups")?;

    let mut groups = HashMap::new();
    for g in &graph.groups {
        if g.id.is_empty() || !(1..=4).contains(&g.tier) {
            return Err(format!("group {}: empty id or bad tier", name(&g.id)));
        }
        if groups.insert(g.id.as_str(), g.tier).is_some() {
            return Err(format!("duplicate group id {}", name(&g.id)));
        }
    }

    let mut index = HashMap::new();
    let mut iris = HashSet::new();
    for (i, c) in graph.concepts.iter().enumerate() {
        if c.id.trim().is_empty() {
            return Err("a concept has an empty id".into());
        }
        if !(1..=4).contains(&c.tier) {
            return Err(format!("{}: tier {} is not 1 to 4", name(&c.id), c.tier));
        }
        if index.insert(c.id.as_str(), i).is_some() {
            return Err(format!("duplicate concept id {}", name(&c.id)));
        }
        if c.iri.as_deref().is_some_and(|iri| !iris.insert(iri)) {
            return Err(format!("duplicate IRI on {}", name(&c.id)));
        }
        if groups.get(c.group.as_str()) != Some(&c.tier) {
            return Err(format!(
                "{}: group {} is unknown or of another tier",
                name(&c.id),
                name(&c.group)
            ));
        }
    }

    let mut ids = HashSet::new();
    // Hierarchy only: other relations may well form loops.
    let mut parents = vec![Vec::new(); graph.concepts.len()];
    for r in &graph.relations {
        if r.id.is_empty() || !ids.insert(r.id.as_str()) {
            return Err(format!("empty or duplicate relation id {}", name(&r.id)));
        }
        let end = |id: &str| {
            index
                .get(id)
                .copied()
                .ok_or_else(|| format!("{}: dangling, no concept {}", name(&r.id), name(id)))
        };
        let (from, to) = (end(&r.source)?, end(&r.target)?);
        if provider(&r.source).is_some_and(|p| provider(&r.target).is_some_and(|q| p != q)) {
            return Err(format!(
                "{} references {}, another provider",
                name(&r.source),
                name(&r.target)
            ));
        }
        let hierarchy = r.predicate == SUBCLASS || r.predicate == SUBPROPERTY;
        if (hierarchy || r.predicate == TYPE) && graph.concepts[to].tier > graph.concepts[from].tier
        {
            return Err(format!(
                "tier inversion: {} specialises {}",
                name(&r.source),
                name(&r.target)
            ));
        }
        if hierarchy {
            parents[from].push(to);
        }
    }
    shapes(graph)?;
    walk(graph, &parents)
}

/// The visualizer accepts only these kinds and value types; anything else
/// would make our export of it unloadable there.
fn shapes(graph: &ConceptGraph) -> Result<(), String> {
    let scalar = |v: &Value| v.is_string() || v.is_number() || v.is_boolean();
    for c in &graph.concepts {
        let kind = c.kind.as_deref().is_none_or(|k| KINDS.contains(&k));
        let properties = c
            .properties
            .iter()
            .flat_map(BTreeMap::values)
            .all(|v| scalar(v) || v.as_array().is_some_and(|a| a.iter().all(Value::is_string)));
        if !kind || !properties {
            return Err(format!("{}: bad kind or properties", name(&c.id)));
        }
    }
    for r in &graph.relations {
        if !r.metadata.iter().flat_map(BTreeMap::values).all(scalar) {
            return Err(format!("{}: bad metadata", name(&r.id)));
        }
    }
    Ok(())
}

/// Parents first (Kahn), so cycles are found without recursion.
fn walk(graph: &ConceptGraph, parents: &[Vec<usize>]) -> Result<(), String> {
    let mut children = vec![Vec::new(); parents.len()];
    for (i, list) in parents.iter().enumerate() {
        for &p in list {
            children[p].push(i);
        }
    }
    let prov = |i: usize, term: &str| {
        let c = &graph.concepts[i];
        c.id.eq_ignore_ascii_case(&format!("prov:{term}"))
            || c.iri.as_deref().is_some_and(|iri| {
                iri.strip_prefix(PROV)
                    .is_some_and(|local| local.eq_ignore_ascii_case(term))
            })
    };
    let mut waiting: Vec<usize> = parents.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..parents.len()).filter(|&i| waiting[i] == 0).collect();
    let mut kind = vec![(false, false); parents.len()];
    let mut done = 0;
    while let Some(i) = ready.pop() {
        done += 1;
        kind[i] = parents[i]
            .iter()
            .fold((prov(i, "activity"), prov(i, "entity")), |k, &p| {
                (k.0 || kind[p].0, k.1 || kind[p].1)
            });
        if kind[i] == (true, true) {
            return Err(format!(
                "{} is both an activity and an entity",
                name(&graph.concepts[i].id)
            ));
        }
        for &child in &children[i] {
            waiting[child] -= 1;
            if waiting[child] == 0 {
                ready.push(child);
            }
        }
    }
    if done == parents.len() {
        return Ok(());
    }
    // What is left is on or below a cycle; walking upwards ends on one.
    let mut at = waiting.iter().position(|&n| n > 0).unwrap_or_default();
    let mut seen = HashSet::new();
    while seen.insert(at) {
        match parents[at].iter().find(|&&p| waiting[p] > 0) {
            Some(&p) => at = p,
            None => break,
        }
    }
    Err(format!("cycle through {}", name(&graph.concepts[at].id)))
}
