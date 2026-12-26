//! Build provenance shipped inside the signed pack (plan 13 task 2, 13-TC-10).

#[path = "../support/packs.rs"]
mod support;

use std::collections::BTreeMap;

use mcli_packs::{build, build_at, Bundle, VerifiedPack, VerifyError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::*;

const PACK_ID: &str = "urn:mcli:pack:org/sec@1.0.0";
const REFERENCE: &str = "https://owasp.org/Top10/A03/#prevention";

fn spec<'a>() -> Spec<'a> {
    Spec {
        rules: &[(
            "r/one",
            "enforce",
            "reference: \"https://owasp.org/Top10/A03/#prevention\"",
        )],
        extra: "ontology_revision: sha256:abababababababababababababababababababababababababababababababab\n",
        ..pack("org/sec", "1.0.0", "security")
    }
}

fn tree(spec: &Spec) -> tempfile::TempDir {
    let src = tempfile::tempdir().unwrap();
    source_tree(src.path(), spec);
    src
}

fn node<'a>(graph: &'a [Value], id: &str) -> &'a Value {
    let mut found = graph.iter().filter(|n| n["@id"] == id);
    let node = found
        .next()
        .unwrap_or_else(|| panic!("no {id} in {graph:#?}"));
    assert!(found.next().is_none(), "{id} appears twice");
    node
}

fn refs(value: &Value) -> Vec<&str> {
    match value {
        Value::Array(items) => items.iter().map(|v| v["@id"].as_str().unwrap()).collect(),
        one => vec![one["@id"].as_str().unwrap()],
    }
}

fn source(path: &str) -> String {
    format!("urn:mcli:source:org/sec/{path}")
}

// 13-TC-10
#[test]
fn a_verified_pack_traces_to_each_source_and_digest() {
    let w = World::new();
    let pack = w.verified(&spec());
    let graph = pack.provenance();

    let generated = node(&graph, PACK_ID);
    assert_eq!(generated["@type"], "prov:Entity");
    let activity = node(&graph, refs(&generated["prov:wasGeneratedBy"])[0]);
    assert_eq!(activity["@type"], "prov:Activity");
    assert_eq!(activity["mcli:concept"], json!(["dev:pack-build"]));
    assert!(activity.get("prov:startedAtTime").is_none());

    let used = refs(&activity["prov:used"]);
    for path in ["mcli-pack.yaml", "rules/0.scm", "rules/0.md"] {
        let id = source(path);
        assert!(used.contains(&id.as_str()), "{id}: {used:?}");
        let want: String = Sha256::digest(&pack.files()[path])
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(node(&graph, &id)["mcli:sha256"], format!("sha256:{want}"));
    }
    let ontology = format!("urn:mcli:ontology:sha256:{}", "ab".repeat(32));
    assert!(used.contains(&ontology.as_str()), "{used:?}");
    node(&graph, &ontology);
    node(&graph, refs(&activity["prov:wasAssociatedWith"])[0]);

    let rule = node(&graph, "urn:mcli:rule:r/one");
    let derived = refs(&rule["prov:wasDerivedFrom"]);
    for id in [
        PACK_ID.to_string(),
        source("rules/0.scm"),
        source("rules/0.md"),
    ] {
        assert!(derived.contains(&id.as_str()), "{id}: {derived:?}");
    }
    let primary = format!("urn:mcli:source:{REFERENCE}");
    assert_eq!(refs(&rule["prov:hadPrimarySource"]), [primary.as_str()]);
    node(&graph, &primary);

    let digested = node(&graph, &format!("{PACK_ID}#{}", pack.digest()));
    assert_eq!(refs(&digested["prov:specializationOf"]), [PACK_ID]);
}

#[test]
fn output_is_deterministic_and_times_come_only_from_the_epoch() {
    let src = tree(&spec());
    let bytes = |epoch| build_at(src.path(), epoch).unwrap().0.to_bytes();
    assert_eq!(bytes(None), bytes(None));
    assert_eq!(bytes(Some(NOW)), bytes(Some(NOW)));
    assert_ne!(bytes(None), bytes(Some(NOW)));

    let w = World::new();
    let signed = build_at(src.path(), Some(NOW))
        .unwrap()
        .0
        .sign(&w.key, None)
        .unwrap();
    let graph = VerifiedPack::verify(&signed.to_bytes(), &w.trust(), now())
        .unwrap()
        .provenance();
    let activity = node(&graph, "urn:mcli:activity:pack-build:org/sec@1.0.0");
    assert_eq!(activity["prov:startedAtTime"], "2027-01-15T08:00:00Z");
    assert_eq!(activity["prov:endedAtTime"], "2027-01-15T08:00:00Z");
}

#[test]
fn a_source_directory_cannot_supply_its_own_provenance() {
    let src = tree(&spec());
    std::fs::write(src.path().join("prov.jsonld"), "{}").unwrap();
    let why = build(src.path()).unwrap_err().to_string();
    assert!(why.contains("prov.jsonld"), "{why}");

    std::fs::remove_file(src.path().join("prov.jsonld")).unwrap();
    std::fs::create_dir(src.path().join("prov.jsonld")).unwrap();
    assert!(build(src.path()).is_err());
}

#[test]
fn a_bad_reference_is_refused() {
    let long = format!("reference: \"https://a.example/{}#s\"", "a".repeat(1100));
    for extra in [
        "reference: \"http://a.example/x#s\"",
        "reference: \"https://a.example/x\"",
        "reference: \"https://user:pw@a.example/x#s\"",
        "reference: \"https://a.example/a b#s\"",
        long.as_str(),
    ] {
        let rules = [("r/one", "enforce", extra)];
        let src = tree(&Spec {
            rules: &rules,
            ..spec()
        });
        let why = build(src.path()).unwrap_err().to_string();
        assert!(why.contains("reference"), "{extra}: {why}");
    }
}

fn files_of(bundle: &Bundle) -> BTreeMap<String, Vec<u8>> {
    let gz = flate2::read::GzDecoder::new(&bundle.archive[..]);
    tar::Archive::new(gz)
        .entries()
        .unwrap()
        .map(|e| {
            let mut e = e.unwrap();
            let path = e.path().unwrap().to_str().unwrap().to_string();
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut data).unwrap();
            (path, data)
        })
        .collect()
}

/// An archive of exactly these files, signed with a trusted key.
fn sign(w: &World, files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, path, &data[..]).unwrap();
    }
    let archive = tar.into_inner().unwrap().finish().unwrap();
    Bundle::from_archive(archive)
        .sign(&w.key, None)
        .unwrap()
        .to_bytes()
}

#[test]
fn a_pack_without_provenance_still_verifies() {
    let w = World::new();
    let mut files = files_of(&build(tree(&spec()).path()).unwrap().0);
    files.remove("prov.jsonld").unwrap();
    let pack = VerifiedPack::verify(&sign(&w, &files), &w.trust(), now()).unwrap();
    let graph = pack.provenance();
    assert_eq!(graph.len(), 1, "{graph:#?}");
    assert_eq!(graph[0]["@id"], format!("{PACK_ID}#{}", pack.digest()));
    assert_eq!(refs(&graph[0]["prov:specializationOf"]), [PACK_ID]);
}

#[test]
fn provenance_that_is_not_this_packs_is_refused() {
    let w = World::new();
    let good = files_of(&build(tree(&spec()).path()).unwrap().0);
    let text = String::from_utf8(good["prov.jsonld"].clone()).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    let with = |change: &dyn Fn(&mut Value)| {
        let mut doc = doc.clone();
        change(&mut doc);
        serde_json::to_vec(&doc).unwrap()
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not json", b"{".to_vec()),
        (
            "other pack",
            text.replace("org/sec", "org/other").into_bytes(),
        ),
        (
            "other digest",
            text.replace("\"sha256:", "\"sha256:0").into_bytes(),
        ),
        ("unknown top key", with(&|d| d["extra"] = json!(1))),
        (
            "unknown node key",
            with(&|d| d["@graph"][0]["extra"] = json!(1)),
        ),
        (
            "extra node",
            with(&|d| {
                let graph = d["@graph"].as_array_mut().unwrap();
                graph.push(json!({"@id": "urn:mcli:rule:other", "@type": "prov:Entity"}));
            }),
        ),
        (
            "bad time",
            with(&|d| {
                for n in d["@graph"].as_array_mut().unwrap() {
                    if n["@type"] == "prov:Activity" {
                        n["prov:startedAtTime"] = json!("yesterday");
                    }
                }
            }),
        ),
        ("too large", vec![b' '; 5 * 1024 * 1024]),
        ("deeply nested", vec![b'['; 100_000]),
    ];
    let mut files = good.clone();
    assert!(VerifiedPack::verify(&sign(&w, &files), &w.trust(), now()).is_ok());
    for (name, bytes) in cases {
        files.insert("prov.jsonld".into(), bytes);
        let got = VerifiedPack::verify(&sign(&w, &files), &w.trust(), now());
        assert!(
            matches!(&got, Err(VerifyError::Archive(why)) if why.contains("prov.jsonld")),
            "{name}: {:?}",
            got.map(|_| ())
        );
    }
}
