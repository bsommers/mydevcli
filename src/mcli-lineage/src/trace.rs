//! Walking from something back to what explains it, and writing that as PROV-O.

use std::collections::{BTreeSet, VecDeque};
use std::time::UNIX_EPOCH;

use mcli_core::Env;
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use crate::node::{ACTIVITY, AGENT, ENTITY, TYPES};
use crate::store::ProvStore;
use crate::Result;

const MAX_DEPTH: usize = 512;
const MAX_NODES: usize = 5_000;
const MAX_EDGES: usize = 50_000;

/// A relation that is kept. The discriminant is stored, so only append.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    Used,
    WasGeneratedBy,
    WasDerivedFrom,
    HadPrimarySource,
    WasAttributedTo,
    SpecializationOf,
    WasAssociatedWith,
    WasInformedBy,
    WasInfluencedBy,
    QualifiedAssociation,
    ActedOnBehalfOf,
}

impl Relation {
    const ALL: [(Relation, &'static str); 11] = [
        (Self::Used, "prov:used"),
        (Self::WasGeneratedBy, "prov:wasGeneratedBy"),
        (Self::WasDerivedFrom, "prov:wasDerivedFrom"),
        (Self::HadPrimarySource, "prov:hadPrimarySource"),
        (Self::WasAttributedTo, "prov:wasAttributedTo"),
        (Self::SpecializationOf, "prov:specializationOf"),
        (Self::WasAssociatedWith, "prov:wasAssociatedWith"),
        (Self::WasInformedBy, "prov:wasInformedBy"),
        (Self::WasInfluencedBy, "prov:wasInfluencedBy"),
        (Self::QualifiedAssociation, "prov:qualifiedAssociation"),
        (Self::ActedOnBehalfOf, "prov:actedOnBehalfOf"),
    ];

    /// The compact IRI, such as `prov:used`.
    pub fn key(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let found = Self::ALL.iter().find(|(_, k)| *k == key);
        // The association is an object, read apart from the plain references.
        found
            .map(|(r, _)| *r)
            .filter(|r| *r != Self::QualifiedAssociation)
    }

    /// Kinds that the relation implies of its subject and object.
    pub(crate) fn kinds(self) -> (u8, u8) {
        match self {
            Self::Used => (ACTIVITY, ENTITY),
            Self::WasGeneratedBy => (ENTITY, ACTIVITY),
            Self::WasDerivedFrom | Self::HadPrimarySource | Self::SpecializationOf => {
                (ENTITY, ENTITY)
            }
            Self::WasAttributedTo => (ENTITY, AGENT),
            Self::WasAssociatedWith | Self::QualifiedAssociation => (ACTIVITY, AGENT),
            Self::WasInformedBy => (ACTIVITY, ACTIVITY),
            Self::WasInfluencedBy => (0, 0),
            Self::ActedOnBehalfOf => (AGENT, AGENT),
        }
    }

    /// Does following this from a node of `kind` explain how it came to be?
    /// Nothing is followed backwards, so two files under one rule stay apart.
    fn explains(self, kind: u8) -> bool {
        // Every other relation implies the kind it is followed from.
        self != Self::WasInfluencedBy || kind & ACTIVITY != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edge {
    pub relation: Relation,
    /// Empty only for an association that names a plan and no agent.
    pub target: String,
    /// The plan of a qualified association: the verb or rule followed.
    pub plan: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub types: Vec<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub outcome: Option<String>,
    pub concepts: Vec<String>,
    pub edges: Vec<Edge>,
}

/// What a lineage question is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ref {
    Entity(String),
    /// Several entities, asked about together.
    Entities(Vec<String>),
    /// The content last recorded at this path. Content changed since without a
    /// record is not seen: ask by entity for that.
    Path(String),
    Commit(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageGraph {
    /// Something generated or derived the thing asked about.
    pub found: bool,
    /// Sorted by id.
    pub nodes: Vec<Node>,
    /// Why the answer may be incomplete.
    pub gaps: Vec<String>,
}

struct NoEnv;

impl Env for NoEnv {
    fn var(&self, _: &str) -> Option<std::ffi::OsString> {
        None
    }
}

impl LineageGraph {
    /// PROV-O as JSON-LD. It is built from the recorded graph only, so no path
    /// or commit id can be in it; the same graph gives the same bytes.
    pub fn to_jsonld(&self) -> Value {
        let base = mcli_contracts::base_iri(&NoEnv).expect("the configured base IRI is usable");
        let reference = |iri: &str| json!({ "@id": iri });
        let one_or_many = |mut values: Vec<Value>| match values.len() {
            1 => values.remove(0),
            _ => Value::Array(values),
        };
        let graph: Vec<Value> = self
            .nodes
            .iter()
            .map(|node| {
                let mut map = Map::new();
                map.insert("@id".into(), node.id.clone().into());
                if !node.types.is_empty() {
                    let types = node.types.iter().map(|t| t.as_str().into()).collect();
                    map.insert("@type".into(), one_or_many(types));
                }
                for (key, value) in [
                    ("prov:startedAtTime", &node.started_at),
                    ("prov:endedAtTime", &node.ended_at),
                    ("mcli:outcome", &node.outcome),
                ] {
                    if let Some(value) = value {
                        map.insert(key.into(), value.clone().into());
                    }
                }
                if !node.concepts.is_empty() {
                    map.insert("mcli:concept".into(), node.concepts.clone().into());
                }
                for (relation, key) in Relation::ALL {
                    let values: Vec<Value> = node
                        .edges
                        .iter()
                        .filter(|e| e.relation == relation)
                        .map(|e| {
                            if relation != Relation::QualifiedAssociation {
                                return reference(&e.target);
                            }
                            let mut a = json!({ "@type": "prov:Association" });
                            if !e.target.is_empty() {
                                a["prov:agent"] = reference(&e.target);
                            }
                            if let Some(plan) = &e.plan {
                                a["prov:hadPlan"] = reference(plan);
                            }
                            a
                        })
                        .collect();
                    if !values.is_empty() {
                        map.insert(key.into(), one_or_many(values));
                    }
                }
                Value::Object(map)
            })
            .collect();
        json!({
            "@context": { "prov": "http://www.w3.org/ns/prov#", "mcli": format!("{base}ns#") },
            "@graph": graph,
        })
    }
}

/// A node that was recorded itself, not merely referred to.
fn load(store: &ProvStore, id: &str) -> Result<Option<(u8, Node)>> {
    let row = store
        .conn
        .prepare_cached(
            "SELECT kind, types, started, ended, outcome, concepts FROM nodes
             WHERE id = ?1 AND declared = 1",
        )?
        .query_row([id], |r| {
            let mask: u8 = r.get(1)?;
            let concepts: String = r.get(5)?;
            let types = TYPES
                .iter()
                .enumerate()
                .filter(|(bit, _)| mask & (1 << bit) != 0)
                .map(|(_, (name, _))| (*name).to_owned())
                .collect::<BTreeSet<_>>();
            Ok((
                r.get(0)?,
                Node {
                    id: id.to_owned(),
                    types: types.into_iter().collect(),
                    started_at: r.get(2)?,
                    ended_at: r.get(3)?,
                    outcome: r.get(4)?,
                    concepts: concepts.split_whitespace().map(str::to_owned).collect(),
                    edges: Vec::new(),
                },
            ))
        })
        .optional()?;
    Ok(row)
}

fn edges(store: &ProvStore, id: &str, limit: usize) -> Result<Vec<Edge>> {
    let mut query = store.conn.prepare_cached(
        "SELECT pred, dst, plan FROM edges WHERE src = ?1 ORDER BY pred, dst, plan LIMIT ?2",
    )?;
    let rows = query.query_map(rusqlite::params![id, limit as i64], |r| {
        let pred = usize::from(r.get::<_, u8>(0)?);
        let target: String = r.get(1)?;
        let plan: String = r.get(2)?;
        Ok(Relation::ALL.get(pred).map(|(relation, _)| Edge {
            relation: *relation,
            target,
            plan: Some(plan).filter(|p| !p.is_empty()),
        }))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().flatten().collect())
}

fn roots(store: &ProvStore, r: &Ref) -> Result<Vec<String>> {
    let (sql, key) = match r {
        Ref::Entity(iri) => return Ok(vec![iri.clone()]),
        Ref::Entities(iris) => return Ok(iris.clone()),
        Ref::Path(path) => (
            "SELECT entity FROM paths WHERE path = ?1
             ORDER BY recorded_at DESC, rowid DESC LIMIT 1",
            path.clone(),
        ),
        Ref::Commit(id) => (
            "SELECT entity FROM commits WHERE commit_id = ?1 ORDER BY entity",
            id.to_ascii_lowercase(),
        ),
    };
    let mut query = store.conn.prepare_cached(sql)?;
    let rows = query.query_map([key], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What the store knows it has lost.
fn losses(store: &ProvStore) -> Result<Vec<String>> {
    let mut gaps = Vec::new();
    let lost = store.gap_count()?;
    if lost > 0 {
        gaps.push(format!("{lost} records could not be stored"));
    }
    if let Some(report) = store.last_prune()? {
        let since = report.older_than.duration_since(UNIX_EPOCH);
        gaps.push(format!(
            "{} nodes and {} relations recorded before Unix time {} were pruned",
            report.nodes,
            report.edges,
            since.unwrap_or_default().as_secs()
        ));
    }
    Ok(gaps)
}

/// The graph behind `r`. Nothing is reported that was not recorded; if nothing
/// generated or derived it, `found` is false and there are no nodes.
pub fn trace(store: &ProvStore, r: &Ref) -> Result<LineageGraph> {
    // One view of the store, however many queries.
    let snapshot = store.conn.unchecked_transaction()?;
    let mut gaps = losses(store)?;
    let roots = roots(store, r)?;
    let mut found = false;
    for root in &roots {
        found |= edges(store, root, MAX_EDGES)?.iter().any(|e| {
            matches!(
                e.relation,
                Relation::WasGeneratedBy | Relation::WasDerivedFrom | Relation::HadPrimarySource
            )
        });
    }
    let mut nodes = Vec::new();
    let mut missing = BTreeSet::new();
    let mut truncated = false;
    if found {
        let mut seen: BTreeSet<String> = roots.iter().cloned().collect();
        let mut queue: VecDeque<(String, usize)> = roots.into_iter().map(|id| (id, 0)).collect();
        let mut budget = MAX_EDGES;
        while let Some((id, depth)) = queue.pop_front() {
            if nodes.len() == MAX_NODES || budget == 0 {
                truncated = true;
                break;
            }
            let Some((kind, mut node)) = load(store, &id)? else {
                missing.insert(id);
                continue;
            };
            let mut out = edges(store, &id, budget + 1)?;
            if out.len() > budget {
                out.truncate(budget);
                truncated = true;
            }
            budget -= out.len();
            out.retain(|e| e.relation.explains(kind));
            out.sort();
            for next in out
                .iter()
                .flat_map(|e| [Some(&e.target), e.plan.as_ref()])
                .flatten()
                .filter(|t| !t.is_empty())
            {
                if seen.contains(next) {
                    continue;
                }
                if depth == MAX_DEPTH {
                    truncated = true;
                    continue;
                }
                seen.insert(next.clone());
                queue.push_back((next.clone(), depth + 1));
            }
            node.edges = out;
            nodes.push(node);
        }
    }
    drop(snapshot);
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    gaps.extend(missing.iter().map(|id| format!("no record of {id}")));
    if truncated {
        gaps.push("truncated: the lineage is larger than one answer holds".into());
    }
    Ok(LineageGraph { found, nodes, gaps })
}
