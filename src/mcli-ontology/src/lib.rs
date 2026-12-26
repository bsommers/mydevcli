//! Ontology sources and viewer exports (plan 26).
//!
//! The neutral [`ConceptGraph`] sits between two ports: an [`OntologySource`]
//! yields one, a [`GraphExporter`] turns one into bytes. Each document format is
//! an adapter in its own module; adding one means a module and a line in
//! [`ADAPTERS`], with no change to any caller. No viewer code is linked.

mod check;
mod config;
mod diff;
mod hide;
mod native;
mod read;
mod registry;
mod visualizer;

use std::collections::BTreeMap;
use std::path::Path;

use mcli_core::{ErrorCode, McliError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use config::{record_seen, Config, SourceConfig, ViewerConfig, BUILTIN, CONFIG_FILE};
pub use diff::{diff, Diff};
pub use hide::visible;
pub use read::{MAX_BYTES, MAX_CONCEPTS, MAX_RELATIONS};
pub use registry::RegistrySource;

/// Predicates that place a concept under a parent.
pub const SUBCLASS: &str = "rdfs:subClassOf";
pub const SUBPROPERTY: &str = "rdfs:subPropertyOf";
pub const TYPE: &str = "rdf:type";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConceptGraph {
    pub id: String,
    pub title: String,
    pub groups: Vec<Group>,
    pub concepts: Vec<Concept>,
    pub relations: Vec<Relation>,
}

/// A named set of concepts of one tier: a module or subgraph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub label: String,
    pub tier: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Concept {
    pub id: String,
    #[serde(default, rename = "uri", skip_serializing_if = "Option::is_none")]
    pub iri: Option<String>,
    pub label: String,
    pub tier: u8,
    #[serde(rename = "graphId")]
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub properties: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    pub id: String,
    pub source: String,
    pub target: String,
    pub predicate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, Value>>,
}

impl Relation {
    /// A directed relation whose id is its own triple.
    pub fn new(source: &str, predicate: &str, target: &str) -> Self {
        Self {
            id: format!("{source} {predicate} {target}"),
            source: source.into(),
            target: target.into(),
            predicate: predicate.into(),
            label: None,
            directed: Some(true),
            metadata: None,
        }
    }
}

impl ConceptGraph {
    pub fn concept(&self, id: &str) -> Option<&Concept> {
        self.concepts.iter().find(|c| c.id == id)
    }
}

/// A graph and what it was read from.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub graph: ConceptGraph,
    pub version: String,
    /// `sha256:` of the bytes read; for the built-in registry, its revision.
    pub sha256: String,
}

/// Port: where concepts come from.
pub trait OntologySource {
    /// The graph, only if it passes every check.
    fn load(&self) -> Result<Loaded, McliError>;
}

/// Port: a concept graph as the bytes of one document format.
pub trait GraphExporter: Sync + std::fmt::Debug {
    fn format(&self) -> &'static str;
    fn export(&self, graph: &ConceptGraph) -> Result<Vec<u8>, McliError>;
}

/// One document format: how to write it and how to read it.
pub(crate) trait Adapter: GraphExporter {
    /// The graph and document version. Bounds are checked by the caller.
    fn import(&self, document: Value) -> Result<(ConceptGraph, String), String>;
}

/// Every document format. A new one is added here and nowhere else.
const ADAPTERS: &[&dyn Adapter] = &[&visualizer::Stack, &visualizer::Scene, &native::Graph];

fn adapter(format: &str) -> Option<&'static dyn Adapter> {
    ADAPTERS.iter().copied().find(|a| a.format() == format)
}

/// The names [`exporter`] accepts; each is also a source format.
pub fn formats() -> impl Iterator<Item = &'static str> {
    ADAPTERS.iter().map(|a| a.format())
}

fn unknown_format(format: &str, extra: &[&str]) -> McliError {
    let known: Vec<&str> = ADAPTERS
        .iter()
        .map(|a| -> &str { a.format() })
        .chain(extra.iter().copied())
        .collect();
    McliError::new(
        ErrorCode::Environment,
        format!(
            "unknown ontology format {format:?}; known: {}",
            known.join(", ")
        ),
    )
}

pub fn exporter(format: &str) -> Result<&'static dyn GraphExporter, McliError> {
    match adapter(format) {
        Some(a) => Ok(a),
        None => Err(unknown_format(format, &[])),
    }
}

/// The source that reads `path` as `format`. `base` resolves registry IRIs.
pub fn open(format: &str, path: &Path, base: &str) -> Result<Box<dyn OntologySource>, McliError> {
    if format == registry::FORMAT {
        return Ok(Box::new(RegistrySource::file(path, base)));
    }
    let adapter = adapter(format).ok_or_else(|| unknown_format(format, &[registry::FORMAT]))?;
    Ok(Box::new(read::FileSource::new(path, adapter)))
}
