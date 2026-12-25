//! `graph-1.0.0`: the neutral concept graph itself, for a viewer or tool that
//! reads neither visualizer format.

use mcli_core::{ErrorCode, McliError};
use serde_json::{json, Value};

use crate::{Adapter, ConceptGraph, GraphExporter};

const FORMAT: &str = "graph-1.0.0";

/// Indented JSON with a trailing newline.
pub(crate) fn pretty(value: &Value) -> Result<Vec<u8>, McliError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| McliError::new(ErrorCode::Io, format!("cannot serialise: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[derive(Debug)]
pub(crate) struct Graph;

impl GraphExporter for Graph {
    fn format(&self) -> &'static str {
        FORMAT
    }

    fn export(&self, graph: &ConceptGraph) -> Result<Vec<u8>, McliError> {
        let mut value = json!(graph);
        value["schemaVersion"] = FORMAT.into();
        pretty(&value)
    }
}

impl Adapter for Graph {
    fn import(&self, document: Value) -> Result<(ConceptGraph, String), String> {
        if document["schemaVersion"] != FORMAT {
            return Err(format!("not a {FORMAT} document"));
        }
        let graph = serde_json::from_value(document)
            .map_err(|e| format!("not a {FORMAT} document: {e}"))?;
        Ok((graph, FORMAT.into()))
    }
}
