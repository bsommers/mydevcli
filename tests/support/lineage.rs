//! PROV JSON-LD builders shared by the lineage tests.
#![allow(dead_code)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_lineage::{Local, ProvStore};
use serde_json::{json, Value};
use tempfile::TempDir;

pub fn store() -> (TempDir, ProvStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ProvStore::open(&dir.path().join("lineage/lineage.db")).unwrap();
    (dir, store)
}

pub fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

pub fn local(secs: u64) -> Local {
    Local {
        paths: Vec::new(),
        commit: None,
        recorded_at: at(secs),
    }
}

pub fn file(name: &str) -> String {
    format!("urn:mcli:file:{name}")
}

pub fn entity(id: &str) -> Value {
    json!({ "@id": id, "@type": "prov:Entity" })
}

pub fn id(iri: &str) -> Value {
    json!({ "@id": iri })
}

pub const RULE: &str = "urn:mcli:rule:sec/no-eval";
pub const PACK: &str = "pack:sec@1.0.0#sha256:abc";
pub const SOURCE: &str = "source:https://example.org/std#4.2";
pub const PERSON: &str = "urn:mcli:agent:developer:d1";
pub const SESSION: &str = "urn:mcli:agent:session:s1";

/// An agent action that turns `before` into `after` under `RULE`.
pub fn action(name: &str, before: &str, after: &str) -> Vec<Value> {
    let activity = format!("urn:mcli:activity:{name}");
    vec![
        entity(before),
        json!({ "@id": RULE, "@type": "prov:Entity", "prov:wasDerivedFrom": id(PACK) }),
        json!({ "@id": PACK, "@type": "prov:Entity", "prov:hadPrimarySource": id(SOURCE) }),
        entity(SOURCE),
        json!({
            "@id": activity,
            "@type": "prov:Activity",
            "prov:startedAtTime": "2026-01-01T00:00:00.000Z",
            "prov:endedAtTime": "2026-01-01T00:00:01.000Z",
            "prov:used": [id(before), id(RULE)],
            "prov:wasAssociatedWith": id(SESSION),
            "prov:qualifiedAssociation": {
                "@type": "prov:Association",
                "prov:agent": id(SESSION),
                "prov:hadPlan": id(RULE),
            },
            "mcli:concept": ["mcli:Security"],
        }),
        json!({
            "@id": after,
            "@type": "prov:Entity",
            "prov:wasGeneratedBy": id(&activity),
            "prov:wasDerivedFrom": id(before),
        }),
        json!({ "@id": SESSION, "@type": "prov:SoftwareAgent", "prov:actedOnBehalfOf": id(PERSON) }),
        json!({ "@id": PERSON, "@type": "prov:Person" }),
    ]
}
