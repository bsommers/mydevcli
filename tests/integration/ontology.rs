//! 14-TC-09 and 14-TC-10: the built-in registry binds everything that exists,
//! resolves the golden path, and keeps the ids of the last release.

use std::path::PathBuf;
use std::process::Command;

use mcli_contracts::{registry_breaking_changes, BindingKind, Kind, Registry};
use serde_json::Value;

const FILE: &str = "contracts/ontology/registry.json";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden(name: &str) -> Value {
    let path = root().join("contracts/fixtures/golden").join(name);
    let bytes = std::fs::read(path).unwrap();
    serde_norway::from_slice(&bytes).unwrap()
}

#[test]
fn every_verb_trigger_and_event_type_has_a_binding() {
    let registry = Registry::builtin();
    let spellings = |kind: Kind, pointer: &str| -> Vec<String> {
        let schema = kind.schema();
        let found = schema.pointer(pointer).unwrap().as_array().unwrap();
        found.iter().map(|v| v.as_str().unwrap().into()).collect()
    };
    // Plan 24's verbs.
    let verbs = "bootstrap check scan remediate test commit push report explain";
    let expected = [
        (
            BindingKind::Verb,
            verbs.split(' ').map(String::from).collect(),
        ),
        (
            BindingKind::Trigger,
            spellings(
                Kind::HookRequest,
                "/components/schemas/HookEvalRequest/properties/trigger/enum",
            ),
        ),
        (
            BindingKind::EventType,
            spellings(Kind::Telemetry, "/properties/event_type/enum"),
        ),
    ];
    for (kind, names) in expected {
        for name in names {
            assert!(
                !registry.bound(kind, &name).is_empty(),
                "{kind:?} {name} has no binding"
            );
        }
    }
}

#[test]
fn the_golden_path_names_the_current_revision_and_known_concepts() {
    let registry = Registry::builtin();
    for (name, kind) in [
        ("pack/mcli-pack.yaml", Some(Kind::Pack)),
        ("manifest.json", Some(Kind::Manifest)),
        ("telemetry.json", Some(Kind::Telemetry)),
        ("response.json", Some(Kind::HookResponse)),
        ("lineage.jsonld", None),
    ] {
        let document = golden(name);
        let text = document.to_string();
        assert!(
            text.contains(registry.revision()),
            "{name}: {}",
            registry.revision()
        );
        match kind {
            Some(kind) => assert_eq!(registry.check_document(kind, &document), [], "{name}"),
            None => {
                let nodes = document["@graph"].as_array().unwrap();
                for node in nodes {
                    let ids = node["mcli:concept"].as_array().expect(name);
                    for id in ids {
                        let concept = registry.get(id.as_str().unwrap()).expect(name);
                        assert!(concept.tier >= 3, "{}", concept.id);
                    }
                }
            }
        }
    }
}

// ADR 0007: imported sources are attributed.
#[test]
fn the_notice_names_every_imported_source_and_licence() {
    let notice = std::fs::read_to_string(root().join("NOTICE")).unwrap();
    for c in Registry::builtin().concepts() {
        if c.source.name != "mcli" {
            for term in [&c.source.name, &c.source.licence] {
                assert!(notice.contains(term.as_str()), "{}: {term}", c.id);
            }
        }
    }
}

fn git(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root())
        .args(args)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[test]
fn ids_are_not_removed_or_redefined_since_the_last_tag() {
    let Some(tag) = git(&["describe", "--tags", "--abbrev=0"]) else {
        eprintln!("no tag yet: nothing to compare against");
        return;
    };
    let tag = String::from_utf8(tag).unwrap().trim().to_owned();
    let Some(old) = git(&["show", &format!("{tag}:{FILE}")]) else {
        eprintln!("{tag} has no registry");
        return;
    };
    let old = Registry::parse(&old).expect("tagged registry loads");
    let found = registry_breaking_changes(&old, Registry::builtin());
    assert!(found.is_empty(), "breaking since {tag}: {found:#?}");
}
