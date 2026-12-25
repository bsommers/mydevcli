//! What changed between two ontologies. Concepts match by id, else by IRI.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use crate::{Concept, ConceptGraph, SUBCLASS, SUBPROPERTY, TYPE};

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Diff {
    pub added: Vec<Entry>,
    pub removed: Vec<Entry>,
    /// Same IRI under another id.
    pub renamed: Vec<Change<String>>,
    pub retiered: Vec<Change<u8>>,
    pub reparented: Vec<Change<Vec<String>>>,
    pub relabelled: Vec<Change<String>>,
    /// Relations other than parents, as `source predicate target`.
    pub relations_added: Vec<String>,
    pub relations_removed: Vec<String>,
    /// Changes among tiers 1 and 2 that were not listed.
    pub upper_tier_changes: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub tier: u8,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Change<T> {
    pub id: String,
    pub from: T,
    pub to: T,
}

impl Diff {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn entry(c: &Concept) -> Entry {
    Entry {
        id: c.id.clone(),
        label: c.label.clone(),
        tier: c.tier,
    }
}

type Parents<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;
type Triples<'a> = BTreeSet<(&'a str, &'a str, &'a str)>;

/// Parents by child, and every other relation. Ids are mapped through `alias`.
fn edges<'a>(
    graph: &'a ConceptGraph,
    alias: &HashMap<&'a str, &'a str>,
) -> (Parents<'a>, Triples<'a>) {
    let name = |id: &'a str| alias.get(id).copied().unwrap_or(id);
    let mut parents = BTreeMap::<_, BTreeSet<_>>::new();
    let mut others = BTreeSet::new();
    for r in &graph.relations {
        let (source, target) = (name(&r.source), name(&r.target));
        if [SUBCLASS, SUBPROPERTY, TYPE].contains(&r.predicate.as_str()) {
            parents.entry(source).or_default().insert(target);
        } else {
            others.insert((source, r.predicate.as_str(), target));
        }
    }
    (parents, others)
}

/// Changes from `old` to `new`. Unless `all_tiers`, nothing of tiers 1 and 2
/// is named; such changes are only counted.
pub fn diff(old: &ConceptGraph, new: &ConceptGraph, all_tiers: bool) -> Diff {
    let ids: HashMap<&str, &Concept> = new.concepts.iter().map(|c| (c.id.as_str(), c)).collect();
    let by_iri: HashMap<&str, &Concept> = new
        .concepts
        .iter()
        .filter_map(|c| Some((c.iri.as_deref()?, c)))
        .collect();
    let was: HashMap<&str, &Concept> = old.concepts.iter().map(|c| (c.id.as_str(), c)).collect();

    let mut out = Diff::default();
    // New id -> old id, for those matched by IRI.
    let mut alias = HashMap::new();
    let mut matched = BTreeSet::new();
    let mut pairs = Vec::new();
    let show = |tier: u8| all_tiers || tier >= 3;
    for c in &old.concepts {
        let now = ids.get(c.id.as_str()).copied().or_else(|| {
            let now = *by_iri.get(c.iri.as_deref()?)?;
            (!was.contains_key(now.id.as_str())).then_some(now)
        });
        match now {
            Some(now) if matched.insert(now.id.as_str()) => {
                if now.id != c.id {
                    alias.insert(now.id.as_str(), c.id.as_str());
                }
                pairs.push((c, now));
            }
            _ if show(c.tier) => out.removed.push(entry(c)),
            _ => out.upper_tier_changes += 1,
        }
    }
    for c in new
        .concepts
        .iter()
        .filter(|c| !matched.contains(c.id.as_str()))
    {
        if show(c.tier) {
            out.added.push(entry(c));
        } else {
            out.upper_tier_changes += 1;
        }
    }

    let (old_parents, old_others) = edges(old, &HashMap::new());
    let (new_parents, new_others) = edges(new, &alias);
    // Tier of an id on either side; upper ones are not named.
    let tiers: HashMap<&str, u8> = new
        .concepts
        .iter()
        .map(|c| (alias.get(c.id.as_str()).copied().unwrap_or(&c.id), c.tier))
        .chain(old.concepts.iter().map(|c| (c.id.as_str(), c.tier)))
        .collect();
    let named = |id: &str| {
        if show(tiers.get(id).copied().unwrap_or_default()) {
            id.to_owned()
        } else {
            "(upper tier)".to_owned()
        }
    };
    for (c, now) in pairs {
        let visible = show(c.tier) || show(now.tier);
        let none = BTreeSet::new();
        let from = old_parents.get(c.id.as_str()).unwrap_or(&none);
        let to = new_parents.get(c.id.as_str()).unwrap_or(&none);
        let changes = [
            c.id != now.id,
            c.tier != now.tier,
            from != to,
            c.label != now.label,
        ];
        if !visible {
            out.upper_tier_changes += changes.iter().filter(|&&x| x).count();
            continue;
        }
        let id = || c.id.clone();
        if changes[0] {
            out.renamed.push(Change {
                id: id(),
                from: id(),
                to: now.id.clone(),
            });
        }
        if changes[1] {
            out.retiered.push(Change {
                id: id(),
                from: c.tier,
                to: now.tier,
            });
        }
        if changes[2] {
            out.reparented.push(Change {
                id: id(),
                from: from.iter().map(|p| named(p)).collect(),
                to: to.iter().map(|p| named(p)).collect(),
            });
        }
        if changes[3] {
            out.relabelled.push(Change {
                id: id(),
                from: c.label.clone(),
                to: now.label.clone(),
            });
        }
    }
    let mut hidden = 0;
    let mut listed = |from: &BTreeSet<(&str, &str, &str)>, not: &BTreeSet<(&str, &str, &str)>| {
        let mut list = Vec::new();
        for &(source, predicate, target) in from.difference(not) {
            let upper = [source, target]
                .iter()
                .any(|id| !show(tiers.get(id).copied().unwrap_or_default()));
            if upper {
                hidden += 1;
            } else {
                list.push(format!("{source} {predicate} {target}"));
            }
        }
        list
    };
    out.relations_added = listed(&new_others, &old_others);
    out.relations_removed = listed(&old_others, &new_others);
    out.upper_tier_changes += hidden;
    out
}
