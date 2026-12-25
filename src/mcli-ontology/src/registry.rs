//! The built-in registry and registry files as sources. A file passes the
//! checks `mcli_contracts::Registry` applies to the built-in one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mcli_contracts::Registry;
use mcli_core::McliError;

use crate::{read, Concept, ConceptGraph, Group, Loaded, OntologySource, Relation, SUBCLASS};

pub(crate) const FORMAT: &str = "registry";

pub struct RegistrySource {
    /// `None` for the registry compiled into this build.
    path: Option<PathBuf>,
    base: String,
}

impl RegistrySource {
    /// `base` is the base of our own IRIs (`mcli_contracts::base_iri`).
    pub fn builtin(base: &str) -> Self {
        Self {
            path: None,
            base: base.into(),
        }
    }

    pub fn file(path: &Path, base: &str) -> Self {
        Self {
            path: Some(path.into()),
            base: base.into(),
        }
    }

    fn loaded(&self, registry: &Registry, sha256: String) -> Loaded {
        let mut groups = BTreeMap::new();
        let mut concepts = Vec::new();
        let mut relations = Vec::new();
        for c in registry.concepts() {
            let module = c.id.split(':').next().unwrap_or_default();
            let group = format!("{module}.t{}", c.tier);
            groups.entry(group.clone()).or_insert_with(|| Group {
                id: group.clone(),
                label: module.into(),
                tier: c.tier,
                domain: Some(module.into()),
                color_token: Some(format!("tier-{}", c.tier)),
                description: None,
            });
            let mut properties = BTreeMap::from([
                ("source".to_owned(), c.source.name.clone().into()),
                ("licence".to_owned(), c.source.licence.clone().into()),
            ]);
            if !c.tags.is_empty() {
                let mut tags = c.tags.clone();
                tags.sort();
                properties.insert("tags".into(), tags.into());
            }
            concepts.push(Concept {
                id: c.id.clone(),
                iri: registry.iri(&c.id, &self.base),
                label: c.label.clone(),
                tier: c.tier,
                group,
                kind: Some(if c.tier == 4 { "instance" } else { "class" }.into()),
                description: None,
                properties: Some(properties),
                constraints: None,
                source_ref: c.source.url.clone(),
            });
            let parents = c.parents.iter().map(|p| (SUBCLASS, p));
            let links = c.links.iter().map(|l| (l.rel.as_str(), &l.id));
            let replaced = c.replaced_by.iter().map(|r| ("replacedBy", r));
            relations.extend(
                parents
                    .chain(links)
                    .chain(replaced)
                    .map(|(predicate, target)| Relation::new(&c.id, predicate, target)),
            );
        }
        concepts.sort_by(|a, b| a.id.cmp(&b.id));
        relations.sort_by(|a, b| a.id.cmp(&b.id));
        let version = registry.document().registry_version.clone();
        Loaded {
            graph: ConceptGraph {
                id: "mcli-concept-registry".into(),
                title: "mcli concept registry".into(),
                groups: groups.into_values().collect(),
                concepts,
                relations,
            },
            version,
            sha256,
        }
    }
}

impl OntologySource for RegistrySource {
    fn load(&self) -> Result<Loaded, McliError> {
        let Some(path) = &self.path else {
            let registry = Registry::builtin();
            return Ok(self.loaded(registry, registry.revision().into()));
        };
        let bytes = read::bytes(path)?;
        let registry = Registry::parse(&bytes).map_err(|faults| {
            let shown: Vec<String> = faults.iter().take(5).map(ToString::to_string).collect();
            read::invalid(path, shown.join("; "))
        })?;
        let graph = self.loaded(&registry, read::sha256(&bytes));
        // The counts also bound what a registry file can bring in.
        crate::check::check(&graph.graph).map_err(|why| read::invalid(path, why))?;
        Ok(graph)
    }
}
