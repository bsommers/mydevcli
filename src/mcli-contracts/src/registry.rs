//! The concept registry (ADR 0007, plan 14 part A): short ids mapped to IRIs,
//! their checks, and the concept rules a schema cannot express.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::OnceLock;

use mcli_core::Env;
use mcli_core::{ErrorCode, McliError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{decode, Fault, Kind};

/// Overrides the configured base of our own IRIs.
pub const BASE_IRI_VAR: &str = "MCLI_ONTOLOGY_BASE_IRI";

const BUILTIN: &str = include_str!("../../../contracts/ontology/registry.json");
const CONFIG: &str = include_str!("../../../contracts/ontology/config.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryDocument {
    pub registry_version: String,
    pub concepts: Vec<Concept>,
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Concept {
    pub id: String,
    /// Relative to the base IRI for our own terms, absolute for imported ones.
    pub iri: String,
    pub tier: u8,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub status: ConceptStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Link {
    pub rel: String,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConceptStatus {
    Active,
    Deprecated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub licence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    Verb,
    Trigger,
    EventType,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub kind: BindingKind,
    pub name: String,
    pub concepts: Vec<String>,
}

/// A registry that passed every check.
#[derive(Debug)]
pub struct Registry {
    document: RegistryDocument,
    index: BTreeMap<String, usize>,
    revision: String,
}

fn valid_base(base: &str) -> bool {
    base.contains("://") && base.ends_with('/') && !base.contains(char::is_whitespace)
}

fn configured_base() -> String {
    let config: Value = serde_json::from_str(CONFIG).expect("embedded config is JSON");
    let base = config["base_iri"].as_str().expect("config has base_iri");
    assert!(valid_base(base), "configured base IRI is not usable");
    base.to_owned()
}

/// The base of our own IRIs: [`BASE_IRI_VAR`], else `contracts/ontology/config.json`.
pub fn base_iri(env: &dyn Env) -> Result<String, McliError> {
    let Some(value) = env.var(BASE_IRI_VAR) else {
        return Ok(configured_base());
    };
    value
        .into_string()
        .ok()
        .filter(|base| valid_base(base))
        .ok_or_else(|| {
            McliError::new(
                ErrorCode::Environment,
                format!("{BASE_IRI_VAR} must be an absolute IRI ending in `/`"),
            )
        })
}

fn expand(iri: &str, base: &str) -> String {
    if iri.contains("://") {
        iri.to_owned()
    } else {
        format!("{base}{iri}")
    }
}

/// The cloud provider module an id belongs to, such as `cloud.aws`.
fn provider(id: &str) -> Option<&str> {
    let module = id.split(':').next()?;
    module.starts_with("cloud.").then_some(module)
}

fn check(document: &RegistryDocument, base: &str) -> Vec<Fault> {
    let mut faults = Vec::new();
    let concepts = &document.concepts;
    let mut index = BTreeMap::new();
    let mut iris = HashSet::new();
    for (i, c) in concepts.iter().enumerate() {
        if index.insert(c.id.as_str(), i).is_some() {
            faults.push(Fault::new(
                format!("/concepts/{i}/id"),
                format!("duplicate id {:?}", c.id),
            ));
        }
        if !iris.insert(expand(&c.iri, base)) {
            faults.push(Fault::new(
                format!("/concepts/{i}/iri"),
                format!("duplicate IRI {:?} on {:?}", c.iri, c.id),
            ));
        }
    }

    for (i, c) in concepts.iter().enumerate() {
        let references = c
            .parents
            .iter()
            .map(|id| ("parents", id))
            .chain(c.links.iter().map(|l| ("links", &l.id)))
            .chain(c.replaced_by.iter().map(|id| ("replaced_by", id)));
        for (key, id) in references {
            let at = format!("/concepts/{i}/{key}");
            let Some(&target) = index.get(id.as_str()) else {
                faults.push(Fault::new(
                    at,
                    format!("{:?}: unknown concept {id:?}", c.id),
                ));
                continue;
            };
            if provider(&c.id).is_some_and(|p| provider(id).is_some_and(|q| p != q)) {
                faults.push(Fault::new(
                    at.clone(),
                    format!("{:?} references {id:?}, another provider", c.id),
                ));
            }
            let parent_tier = concepts[target].tier;
            if key == "parents" && parent_tier > c.tier {
                faults.push(Fault::new(
                    at,
                    format!(
                        "tier inversion: {:?} (tier {}) specialises {id:?} (tier {parent_tier})",
                        c.id, c.tier
                    ),
                ));
            }
        }
    }

    check_hierarchy(concepts, &index, &mut faults);

    let mut bound = BTreeSet::new();
    for (i, b) in document.bindings.iter().enumerate() {
        if !bound.insert((b.kind, b.name.as_str())) {
            faults.push(Fault::new(
                format!("/bindings/{i}"),
                format!("duplicate binding for {:?}", b.name),
            ));
        }
        for id in &b.concepts {
            let tier = index.get(id.as_str()).map(|&n| concepts[n].tier);
            if let Some(message) = named(id, tier) {
                faults.push(Fault::new(format!("/bindings/{i}/concepts"), message));
            }
        }
    }
    faults
}

/// Parents first (Kahn), so cycles and the PROV constraint that nothing is both
/// an activity and an entity are found without recursion.
fn check_hierarchy(concepts: &[Concept], index: &BTreeMap<&str, usize>, faults: &mut Vec<Fault>) {
    let parents: Vec<Vec<usize>> = concepts
        .iter()
        .map(|c| {
            c.parents
                .iter()
                .filter_map(|p| index.get(p.as_str()).copied())
                .collect()
        })
        .collect();
    let mut children = vec![Vec::new(); concepts.len()];
    for (i, list) in parents.iter().enumerate() {
        for &p in list {
            children[p].push(i);
        }
    }
    let mut waiting: Vec<usize> = parents.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..concepts.len()).filter(|&i| waiting[i] == 0).collect();
    // (is an activity, is an entity)
    let mut kind = vec![(false, false); concepts.len()];
    while let Some(i) = ready.pop() {
        let own = (
            concepts[i].id == "prov:activity",
            concepts[i].id == "prov:entity",
        );
        kind[i] = parents[i]
            .iter()
            .fold(own, |k, &p| (k.0 || kind[p].0, k.1 || kind[p].1));
        if kind[i] == (true, true) {
            faults.push(Fault::new(
                format!("/concepts/{i}/parents"),
                format!("{:?} is both an activity and an entity", concepts[i].id),
            ));
        }
        for &child in &children[i] {
            waiting[child] -= 1;
            if waiting[child] == 0 {
                ready.push(child);
            }
        }
    }
    // What is left is on or below a cycle; walking upwards ends on one.
    if let Some(mut at) = waiting.iter().position(|&n| n > 0) {
        let mut seen = HashSet::new();
        while seen.insert(at) {
            match parents[at].iter().find(|&&p| waiting[p] > 0) {
                Some(&p) => at = p,
                None => break,
            }
        }
        faults.push(Fault::new(
            format!("/concepts/{at}/parents"),
            format!("cycle through {:?}", concepts[at].id),
        ));
    }
}

/// What is wrong with naming `id`, given the tier the registry knows it at.
fn named(id: &str, tier: Option<u8>) -> Option<String> {
    match tier {
        None => Some(format!("unknown concept {id:?}")),
        Some(t @ ..=2) => Some(format!("{id:?} is tier {t}; only tier 3 or 4 may be named")),
        Some(_) => None,
    }
}

/// `sha256:` of the registry with sets sorted and IRIs resolved, so order does
/// not matter and a change of configured base does.
fn digest(document: &RegistryDocument, base: &str) -> String {
    let mut canonical = document.clone();
    for c in &mut canonical.concepts {
        c.iri = expand(&c.iri, base);
        c.parents.sort();
        c.links.sort();
        c.tags.sort();
    }
    canonical.concepts.sort_by(|a, b| a.id.cmp(&b.id));
    for b in &mut canonical.bindings {
        b.concepts.sort();
    }
    canonical
        .bindings
        .sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    // `Value` keeps object keys sorted.
    let bytes = serde_json::to_value(&canonical)
        .expect("registry serialises")
        .to_string();
    let hex: String = Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

impl Registry {
    /// The registry compiled into this build.
    pub fn builtin() -> &'static Registry {
        static BUILTIN_REGISTRY: OnceLock<Registry> = OnceLock::new();
        BUILTIN_REGISTRY
            .get_or_init(|| Registry::parse(BUILTIN.as_bytes()).expect("embedded registry loads"))
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, Vec<Fault>> {
        let document: RegistryDocument = decode(Kind::Registry, bytes)?;
        let base = configured_base();
        let faults = check(&document, &base);
        if !faults.is_empty() {
            return Err(faults);
        }
        let index = document
            .concepts
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id.clone(), i))
            .collect();
        let revision = digest(&document, &base);
        Ok(Self {
            document,
            index,
            revision,
        })
    }

    pub fn document(&self) -> &RegistryDocument {
        &self.document
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn concepts(&self) -> impl Iterator<Item = &Concept> {
        self.document.concepts.iter()
    }

    pub fn get(&self, id: &str) -> Option<&Concept> {
        self.index.get(id).map(|&i| &self.document.concepts[i])
    }

    /// The concepts bound to a verb, trigger or event type; empty if unbound.
    pub fn bound(&self, kind: BindingKind, name: &str) -> &[String] {
        self.document
            .bindings
            .iter()
            .find(|b| b.kind == kind && b.name == name)
            .map_or(&[], |b| b.concepts.as_slice())
    }

    /// The full IRI of a concept under `base` (see [`base_iri`]).
    pub fn iri(&self, id: &str, base: &str) -> Option<String> {
        self.get(id).map(|c| expand(&c.iri, base))
    }

    /// The concept rules for a document that already passed its schema: ids are
    /// registered tier 3 or 4 concepts, and packs and manifests carry them.
    pub fn check_document(&self, kind: Kind, document: &Value) -> Vec<Fault> {
        let mut faults = Vec::new();
        match kind {
            Kind::Pack => {
                require_revision(document, &mut faults);
                for list in ["rules", "patterns"] {
                    for (i, item) in document[list].as_array().into_iter().flatten().enumerate() {
                        let at = format!("/{list}/{i}/concepts");
                        self.check_ids(&item["concepts"], &at, true, &mut faults);
                    }
                }
            }
            Kind::Manifest => {
                require_revision(document, &mut faults);
                self.check_ids(&document["concepts"], "/concepts", true, &mut faults);
            }
            Kind::Telemetry => {
                self.check_ids(&document["concepts"], "/concepts", false, &mut faults);
            }
            Kind::HookResponse => {
                let findings = document["findings"].as_array().into_iter().flatten();
                for (i, finding) in findings.enumerate() {
                    let at = format!("/findings/{i}/concepts");
                    self.check_ids(&finding["concepts"], &at, false, &mut faults);
                }
            }
            _ => {}
        }
        faults
    }

    fn check_ids(&self, ids: &Value, at: &str, required: bool, faults: &mut Vec<Fault>) {
        let ids = ids.as_array().map(Vec::as_slice).unwrap_or_default();
        if required && ids.is_empty() {
            faults.push(Fault::new(at, "no concept named"));
        }
        for (i, id) in ids.iter().enumerate() {
            let Some(id) = id.as_str() else { continue };
            if let Some(message) = named(id, self.get(id).map(|c| c.tier)) {
                faults.push(Fault::new(format!("{at}/{i}"), message));
            }
        }
    }
}

fn require_revision(document: &Value, faults: &mut Vec<Fault>) {
    if document["ontology_revision"].as_str().is_none() {
        faults.push(Fault::new(
            "/ontology_revision",
            "the registry revision this was built against is required",
        ));
    }
}

/// Ids removed or redefined between two releases. An id is redefined when its
/// IRI or tier changes, or a parent or link is removed.
pub fn registry_breaking_changes(old: &Registry, new: &Registry) -> Vec<String> {
    let mut found = Vec::new();
    for was in old.concepts() {
        let Some(now) = new.get(&was.id) else {
            found.push(format!("{} removed", was.id));
            continue;
        };
        if now.iri != was.iri
            || now.tier != was.tier
            || !was.parents.iter().all(|p| now.parents.contains(p))
            || !was.links.iter().all(|l| now.links.contains(l))
        {
            found.push(format!("{} redefined", was.id));
        }
    }
    found
}
