//! Adapters for ontology-graph-visualizer's documents: the stack bundle
//! `stack-1.0.0` and the scene IR `1.0.0` (named `scene-1.0.0` here). Field
//! names follow its `src/model/ontologyGraph.ts` and `stackComposer.ts`.

use std::collections::{HashMap, HashSet};

use mcli_core::McliError;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::native::pretty;
use crate::{Adapter, Concept, ConceptGraph, GraphExporter, Group, Relation};

pub(crate) const STACK: &str = "stack-1.0.0";
pub(crate) const SCENE: &str = "scene-1.0.0";

#[derive(Deserialize)]
struct SceneDocument {
    #[serde(rename = "schemaVersion")]
    schema_version: String,
    id: String,
    title: String,
    graphs: Vec<Group>,
    nodes: Vec<Concept>,
    edges: Vec<Relation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StackDocument {
    id: String,
    title: String,
    tier1_foundation: Module,
    tier2_middle: Vec<Module>,
    tier3_domains: Vec<Module>,
    tier4_graphs: Vec<Module>,
    cross_layer_links: Vec<Relation>,
}

#[derive(Deserialize)]
struct Module {
    id: String,
    name: String,
    tier: u8,
    #[serde(default)]
    description: Option<String>,
    graphs: Vec<Group>,
    nodes: Vec<Value>,
    edges: Vec<Relation>,
}

#[derive(Debug)]
pub(crate) struct Scene;

impl GraphExporter for Scene {
    fn format(&self) -> &'static str {
        SCENE
    }

    fn export(&self, graph: &ConceptGraph) -> Result<Vec<u8>, McliError> {
        pretty(&json!({
            "schemaVersion": "1.0.0",
            "id": graph.id,
            "title": graph.title,
            "graphs": graph.groups,
            "nodes": graph.concepts,
            "edges": graph.relations,
        }))
    }
}

impl Adapter for Scene {
    fn import(&self, document: Value) -> Result<(ConceptGraph, String), String> {
        let d: SceneDocument =
            serde_json::from_value(document).map_err(|e| format!("not a scene document: {e}"))?;
        if d.schema_version != "1.0.0" {
            return Err(format!("unsupported schemaVersion {:?}", d.schema_version));
        }
        let graph = ConceptGraph {
            id: d.id,
            title: d.title,
            groups: d.graphs,
            concepts: d.nodes,
            relations: d.edges,
        };
        Ok((graph, SCENE.into()))
    }
}

#[derive(Debug)]
pub(crate) struct Stack;

/// One stack module per group; tier 1 is a single module holding all of it.
/// `nodes` and `edges` are those the module keeps.
fn module(groups: &[&Group], nodes: &[&Concept], edges: &[&Relation], tier: u8) -> Value {
    let first = groups.first();
    let mut module = json!({
        "id": first.map_or("tier1-foundation", |g| g.id.as_str()),
        "name": first.map_or("Foundation (not exported)", |g| g.label.as_str()),
        "tier": tier,
        "graphs": groups,
        "nodes": nodes,
        "edges": edges,
    });
    if let Some(description) = first.and_then(|g| g.description.as_deref()) {
        module["description"] = description.into();
    }
    module
}

impl GraphExporter for Stack {
    fn format(&self) -> &'static str {
        STACK
    }

    fn export(&self, graph: &ConceptGraph) -> Result<Vec<u8>, McliError> {
        // The module a group belongs to: all of tier 1 is one.
        let key: HashMap<&str, &str> = graph
            .groups
            .iter()
            .map(|g| {
                let key = if g.tier == 1 { "" } else { g.id.as_str() };
                (g.id.as_str(), key)
            })
            .collect();
        let mut nodes = HashMap::<&str, Vec<&Concept>>::new();
        let mut module_of = HashMap::new();
        for c in &graph.concepts {
            let at = key.get(c.group.as_str()).copied().unwrap_or_default();
            module_of.insert(c.id.as_str(), at);
            nodes.entry(at).or_default().push(c);
        }
        let mut edges = HashMap::<&str, Vec<&Relation>>::new();
        let mut cross = Vec::new();
        for r in &graph.relations {
            let from = module_of.get(r.source.as_str());
            match from {
                Some(&at) if from == module_of.get(r.target.as_str()) => {
                    edges.entry(at).or_default().push(r);
                }
                _ => cross.push(r),
            }
        }
        let tier = |t: u8| -> Vec<&Group> { graph.groups.iter().filter(|g| g.tier == t).collect() };
        let build = |groups: &[&Group], at: &str, t: u8| {
            let nodes = nodes.get(at).map_or(&[][..], Vec::as_slice);
            let edges = edges.get(at).map_or(&[][..], Vec::as_slice);
            module(groups, nodes, edges, t)
        };
        let modules =
            |t: u8| -> Vec<Value> { tier(t).into_iter().map(|g| build(&[g], &g.id, t)).collect() };
        pretty(&json!({
            "schemaVersion": STACK,
            "stack": {
                "id": graph.id,
                "title": graph.title,
                "tier1Foundation": build(&tier(1), "", 1),
                "tier2Middle": modules(2),
                "tier3Domains": modules(3),
                "tier4Graphs": modules(4),
                "crossLayerLinks": cross,
            },
        }))
    }
}

impl Adapter for Stack {
    /// As the visualizer composes a stack: a node takes its module's tier and,
    /// if its graph is not the module's, the module's first one. Unlike it,
    /// duplicates and dangling edges are refused rather than dropped.
    fn import(&self, mut document: Value) -> Result<(ConceptGraph, String), String> {
        if document["schemaVersion"] != STACK {
            return Err(format!("not a {STACK} stack bundle"));
        }
        let d: StackDocument = serde_json::from_value(document["stack"].take())
            .map_err(|e| format!("not a {STACK} stack bundle: {e}"))?;
        let mut graph = ConceptGraph {
            id: d.id,
            title: d.title,
            relations: Vec::new(),
            ..ConceptGraph::default()
        };
        let modules = std::iter::once(d.tier1_foundation)
            .chain(d.tier2_middle)
            .chain(d.tier3_domains)
            .chain(d.tier4_graphs);
        for mut m in modules {
            if m.graphs.is_empty() {
                // Our own placeholder for an unexported tier has no nodes.
                if m.nodes.is_empty() {
                    continue;
                }
                m.graphs.push(Group {
                    id: m.id,
                    label: m.name,
                    tier: m.tier,
                    domain: None,
                    color_token: None,
                    description: m.description,
                });
            }
            let ids: HashSet<String> = m.graphs.iter().map(|g| g.id.clone()).collect();
            let fallback = m.graphs[0].id.clone();
            graph.groups.extend(m.graphs.into_iter().map(|mut g| {
                g.tier = m.tier;
                g
            }));
            for mut node in m.nodes {
                if !node.is_object() {
                    return Err("a node is not an object".into());
                }
                node["tier"] = m.tier.into();
                if !node["graphId"].as_str().is_some_and(|g| ids.contains(g)) {
                    node["graphId"] = fallback.clone().into();
                }
                graph
                    .concepts
                    .push(serde_json::from_value(node).map_err(|e| format!("bad node: {e}"))?);
            }
            graph.relations.extend(m.edges);
        }
        graph.relations.extend(d.cross_layer_links);
        Ok((graph, STACK.into()))
    }
}
