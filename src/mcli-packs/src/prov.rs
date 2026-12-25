//! The PROV-O graph of a pack build, shipped inside the signed archive (plan
//! 13). It is a function of the manifest, the files and the build time, so a
//! verifier accepts only what it would have written itself.

use std::collections::{BTreeMap, BTreeSet};

use mcli_contracts::{base_iri, Pack};
use mcli_core::Env;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::bundle::hex;

/// The generated file. A source directory may not supply it.
pub(crate) const PROV: &str = "prov.jsonld";
pub(crate) const MAX_PROV: usize = 4 * 1024 * 1024;
/// 9999-12-31T23:59:59Z.
const MAX_EPOCH: u64 = 253_402_300_799;
const PROV_IRI: &str = "http://www.w3.org/ns/prov#";

fn pack_id(pack: &Pack) -> String {
    format!("urn:mcli:pack:{}@{}", pack.name, pack.version)
}

/// Percent-encodes what an IRI cannot hold.
fn escaped(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '\0'..=' '
            | '\x7f'
            | '"'
            | '#'
            | '%'
            | '<'
            | '>'
            | '?'
            | '['
            | ']'
            | '^'
            | '`'
            | '{'
            | '|'
            | '}' => out += &format!("%{:02X}", c as u32),
            _ => out.push(c),
        }
    }
    out
}

fn id(iri: &str) -> Value {
    json!({ "@id": iri })
}

/// The nodes for `files`, which do not include [`PROV`] itself. `times` are the
/// start and end of the build, if known.
fn graph(pack: &Pack, files: &BTreeMap<&str, &[u8]>, times: Option<(&str, &str)>) -> Vec<Value> {
    let this = pack_id(pack);
    let source = |path: &str| format!("urn:mcli:source:{}/{}", pack.name, escaped(path));
    let activity = format!(
        "urn:mcli:activity:pack-build:{}@{}",
        pack.name, pack.version
    );
    let builder = "urn:mcli:agent:build-pipeline";

    let mut used = Vec::new();
    let mut nodes = Vec::new();
    for (path, data) in files {
        let iri = source(path);
        nodes.push(json!({
            "@id": iri,
            "@type": "prov:Entity",
            "mcli:sha256": format!("sha256:{}", hex(&Sha256::digest(data))),
        }));
        used.push(id(&iri));
    }
    if let Some(revision) = &pack.ontology_revision {
        let iri = format!("urn:mcli:ontology:{revision}");
        nodes.push(json!({ "@id": iri, "@type": "prov:Entity" }));
        used.push(id(&iri));
    }

    let mut build = json!({
        "@id": activity,
        "@type": "prov:Activity",
        "mcli:concept": ["dev:pack-build"],
        "prov:used": used,
        "prov:wasAssociatedWith": id(builder),
    });
    if let Some((started, ended)) = times {
        build["prov:startedAtTime"] = json!(started);
        build["prov:endedAtTime"] = json!(ended);
    }
    nodes.push(build);
    nodes.push(json!({ "@id": builder, "@type": "prov:SoftwareAgent" }));
    nodes.push(json!({
        "@id": this,
        "@type": "prov:Entity",
        "mcli:concept": ["dev:pack-version"],
        "prov:wasGeneratedBy": id(&activity),
    }));

    let mut primary = BTreeSet::new();
    for rule in &pack.rules {
        let paths: BTreeSet<&String> = std::iter::once(&rule.source)
            .chain(rule.remediation.as_ref())
            .collect();
        let mut derived = vec![id(&this)];
        derived.extend(paths.into_iter().map(|p| id(&source(p))));
        let mut node = json!({
            "@id": format!("urn:mcli:rule:{}", rule.id),
            "@type": "prov:Entity",
            "mcli:concept": ["dev:rule"],
            "prov:wasDerivedFrom": derived,
        });
        if let Some(reference) = &rule.reference {
            let iri = format!("urn:mcli:source:{reference}");
            node["prov:hadPrimarySource"] = id(&iri);
            primary.insert(iri);
        }
        nodes.push(node);
    }
    nodes.extend(
        primary
            .into_iter()
            .map(|iri| json!({ "@id": iri, "@type": "prov:Entity" })),
    );
    nodes
}

/// `YYYY-MM-DDTHH:MM:SSZ`.
fn rfc3339(secs: u64) -> String {
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn is_time(value: &str) -> bool {
    value.len() == 20
        && value
            .bytes()
            .zip(*b"0000-00-00T00:00:00Z")
            .all(|(b, shape)| match shape {
                b'0' => b.is_ascii_digit(),
                other => b == other,
            })
}

struct NoEnv;

impl Env for NoEnv {
    fn var(&self, _: &str) -> Option<std::ffi::OsString> {
        None
    }
}

/// The file [`build`](crate::build) adds. `epoch` is both times of the build.
pub(crate) fn document(
    pack: &Pack,
    files: &BTreeMap<String, Vec<u8>>,
    epoch: Option<u64>,
) -> Result<Vec<u8>, String> {
    if epoch.is_some_and(|e| e > MAX_EPOCH) {
        return Err("SOURCE_DATE_EPOCH is past the year 9999".into());
    }
    let time = epoch.map(rfc3339);
    let base = base_iri(&NoEnv).map_err(|e| e.to_string())?;
    let document = json!({
        "@context": { "prov": PROV_IRI, "mcli": format!("{base}ns#") },
        "@graph": graph(pack, &sources(files), time.as_deref().map(|t| (t, t))),
    });
    let bytes = serde_json::to_vec(&document).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_PROV {
        return Err(format!("{PROV} is over the {MAX_PROV} byte limit"));
    }
    Ok(bytes)
}

fn sources(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<&str, &[u8]> {
    files
        .iter()
        .filter(|(path, _)| path.as_str() != PROV)
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect()
}

fn keys_are(object: &Map<String, Value>, keys: &[&str]) -> bool {
    object.len() == keys.len() && keys.iter().all(|k| object.contains_key(*k))
}

/// The graph shipped in `files`, if any: only the nodes this pack's manifest
/// and files give. Nothing of another pack and no unknown key gets through.
pub(crate) fn read(pack: &Pack, files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<Value>, String> {
    let Some(bytes) = files.get(PROV) else {
        return Ok(Vec::new());
    };
    if bytes.len() > MAX_PROV {
        return Err(format!("over the {MAX_PROV} byte limit"));
    }
    // serde_json bounds the nesting depth.
    let document: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let Value::Object(mut document) = document else {
        return Err("not an object".into());
    };
    let context_ok = document.get("@context").is_some_and(|c| {
        c.as_object()
            .is_some_and(|c| keys_are(c, &["prov", "mcli"]) && c["mcli"].is_string())
            && c["prov"] == PROV_IRI
    });
    if !keys_are(&document, &["@context", "@graph"]) || !context_ok {
        return Err("unexpected keys or context".into());
    }
    let Some(Value::Array(nodes)) = document.remove("@graph") else {
        return Err("@graph is not a list".into());
    };
    let time = |key: &str| {
        nodes
            .iter()
            .find(|n| n["@type"] == "prov:Activity")
            .and_then(|n| n.get(key))
    };
    let times = match (time("prov:startedAtTime"), time("prov:endedAtTime")) {
        (None, None) => None,
        (Some(Value::String(a)), Some(Value::String(b))) if is_time(a) && is_time(b) => {
            Some((a.as_str(), b.as_str()))
        }
        _ => return Err("bad build times".into()),
    };
    if nodes != graph(pack, &sources(files), times) {
        return Err("does not describe this pack".into());
    }
    Ok(nodes)
}

/// The node naming the signed archive, which cannot hold its own digest.
pub(crate) fn digest_node(pack: &Pack, digest: &str) -> Value {
    let this = pack_id(pack);
    json!({
        "@id": format!("{this}#{digest}"),
        "@type": "prov:Entity",
        "mcli:concept": ["dev:pack-version"],
        "prov:specializationOf": id(&this),
    })
}
