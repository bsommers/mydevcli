//! Reading one PROV JSON-LD node. An allow-list: unknown keys and types are
//! left behind, and each kept value has a checked shape, so no content fits.

use serde_json::{Map, Value};

use crate::trace::Relation;
use crate::{LineageError, Result};

pub(crate) const ENTITY: u8 = 1;
pub(crate) const ACTIVITY: u8 = 2;
pub(crate) const AGENT: u8 = 4;

/// Types that are kept, with the kind each implies. The index is the bit in the
/// stored mask, so only append.
pub(crate) const TYPES: [(&str, u8); 8] = [
    ("prov:Activity", ACTIVITY),
    ("prov:Agent", AGENT),
    ("prov:Entity", ENTITY),
    ("prov:Organization", AGENT),
    ("prov:Person", AGENT),
    ("prov:Plan", ENTITY),
    ("prov:SoftwareAgent", AGENT),
    ("prov:Bundle", ENTITY),
];

const MAX_IRI: usize = 1024;
const MAX_REFS: usize = 4096;
const MAX_CONCEPTS: usize = 64;

pub(crate) struct Link {
    pub relation: Relation,
    /// Empty only for an association that names a plan and no agent.
    pub target: String,
    /// The `prov:hadPlan` of a qualified association, else empty.
    pub plan: String,
}

pub(crate) struct Parsed {
    pub id: String,
    pub types: u8,
    pub started: Option<String>,
    pub ended: Option<String>,
    pub outcome: Option<String>,
    pub concepts: Vec<String>,
    pub links: Vec<Link>,
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(LineageError::Invalid(why.into()))
}

/// An IRI of a namespace the plan names, which cannot hold a path of this
/// machine or a digest of a workspace file.
pub(crate) fn check_iri(iri: &str) -> Result<()> {
    const SCHEMES: [&str; 6] = ["urn:", "pack:", "rule:", "ontology:", "config:", "source:"];
    // The refused value is not echoed: it may be the thing to keep out.
    if iri.len() > MAX_IRI {
        return invalid("an id is too long");
    }
    let named = SCHEMES
        .iter()
        .any(|s| iri.strip_prefix(s).is_some_and(|rest| !rest.is_empty()));
    let plain = |c: char| !c.is_whitespace() && !c.is_control() && !"\"<>\\{}|^`".contains(c);
    if !named || !iri.chars().all(plain) {
        return invalid("an id is not an IRI of a known namespace");
    }
    if iri.starts_with("source:/") || iri.to_ascii_lowercase().contains("file://") {
        return invalid("an id names a local file");
    }
    if let Some(hash) = iri.strip_prefix("urn:mcli:file:") {
        let token = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if hash.is_empty() || !hash.bytes().all(token) {
            return invalid("a file id is not a keyed hash");
        }
    }
    Ok(())
}

fn string(value: &Value) -> Result<&str> {
    value
        .as_str()
        .map_or_else(|| invalid("a string was expected"), Ok)
}

fn many(value: &Value) -> Result<&[Value]> {
    let values = match value {
        Value::Array(values) => values.as_slice(),
        one => std::slice::from_ref(one),
    };
    if values.len() > MAX_REFS {
        return invalid("a property has too many values");
    }
    Ok(values)
}

fn reference(value: &Value) -> Result<String> {
    let iri = string(&value["@id"])?;
    check_iri(iri)?;
    Ok(iri.to_owned())
}

fn time(value: &Value) -> Result<String> {
    let s = string(value)?;
    let shaped = s.len() <= 35
        && s.contains('T')
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b"-:.+TZ".contains(&b));
    if !shaped {
        return invalid("a time is not RFC 3339");
    }
    Ok(s.to_owned())
}

fn outcome(value: &Value) -> Result<String> {
    let s = string(value)?;
    let token = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b);
    if s.is_empty() || s.len() > 32 || !s.bytes().all(token) {
        return invalid("an outcome is not a short name");
    }
    Ok(s.to_owned())
}

fn concept(value: &Value) -> Result<String> {
    let s = match value {
        Value::Object(_) => string(&value["@id"])?,
        other => string(other)?,
    };
    let token = |b: u8| b.is_ascii_alphanumeric() || b":/#_.-".contains(&b);
    if s.is_empty() || s.len() > 256 || s.starts_with('/') || !s.bytes().all(token) {
        return invalid("a concept is not an id");
    }
    Ok(s.to_owned())
}

fn association(value: &Value) -> Result<Link> {
    let part = |key: &str| match value.get(key) {
        Some(v) => reference(v).map(Some),
        None => Ok(None),
    };
    let (agent, plan) = (part("prov:agent")?, part("prov:hadPlan")?);
    if agent.is_none() && plan.is_none() {
        return invalid("a qualified association is not inline");
    }
    Ok(Link {
        relation: Relation::QualifiedAssociation,
        target: agent.unwrap_or_default(),
        plan: plan.unwrap_or_default(),
    })
}

fn types(value: &Value) -> Result<u8> {
    let mut mask = 0;
    for name in many(value)? {
        let name = string(name)?;
        if let Some(bit) = TYPES.iter().position(|(t, _)| *t == name) {
            mask |= 1 << bit;
        }
    }
    Ok(mask)
}

pub(crate) fn parse(value: &Value) -> Result<Parsed> {
    let empty = Map::new();
    let map = value.as_object().unwrap_or(&empty);
    let Some(id) = map.get("@id") else {
        return invalid("a node has no @id");
    };
    let id = string(id)?;
    check_iri(id)?;
    let mut node = Parsed {
        id: id.to_owned(),
        types: 0,
        started: None,
        ended: None,
        outcome: None,
        concepts: Vec::new(),
        links: Vec::new(),
    };
    for (key, value) in map {
        match key.as_str() {
            "@type" => node.types = types(value)?,
            "prov:startedAtTime" => node.started = Some(time(value)?),
            "prov:endedAtTime" => node.ended = Some(time(value)?),
            "mcli:outcome" => node.outcome = Some(outcome(value)?),
            "mcli:concept" => {
                let values = many(value)?;
                if values.len() > MAX_CONCEPTS {
                    return invalid("too many concepts");
                }
                for v in values {
                    node.concepts.push(concept(v)?);
                }
            }
            "prov:qualifiedAssociation" => {
                for v in many(value)? {
                    node.links.push(association(v)?);
                }
            }
            key => {
                if let Some(relation) = Relation::from_key(key) {
                    for v in many(value)? {
                        node.links.push(Link {
                            relation,
                            target: reference(v)?,
                            plan: String::new(),
                        });
                    }
                }
            }
        }
    }
    Ok(node)
}
