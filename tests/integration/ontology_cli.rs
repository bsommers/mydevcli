//! 26-TC-04: source, format and viewer are swapped by configuration only.

#[path = "../support/mod.rs"]
mod support;

use std::path::PathBuf;

use serde_json::{json, Value};
use support::{chmod, script, text, write, Sandbox};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/ontology/ogv-hospitality.stack.json")
        .canonicalize()
        .unwrap()
}

fn run(sandbox: &Sandbox, args: &[&str]) -> std::process::Output {
    let mut all = vec!["ontology"];
    all.extend(args);
    sandbox.mcli(sandbox.dir.path(), &all, b"")
}

fn ok(sandbox: &Sandbox, args: &[&str]) -> Value {
    let out = run(sandbox, args);
    assert!(out.status.success(), "{args:?}: {}", text(&out));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&out)))
}

fn configure(sandbox: &Sandbox, config: Value) {
    let file = sandbox.mcli_home().join("ontology.json");
    write(&file, &config.to_string());
    chmod(&file, 0o600);
}

// 26-TC-04
#[test]
fn source_format_and_viewer_swap_by_configuration() {
    let sandbox = Sandbox::new();

    // No configuration: the built-in registry, and no viewer.
    let built = ok(&sandbox, &["export", "--json"]);
    assert_eq!(built["source"]["name"], "builtin");
    assert_eq!(built["format"], "stack-1.0.0");
    assert!(built["hidden_concepts"].as_u64().unwrap() > 0);
    let none = run(&sandbox, &["view"]);
    assert!(!none.status.success());
    assert!(text(&none).contains("no viewer"), "{}", text(&none));

    let own = sandbox.path("mine.json");
    let out = run(
        &sandbox,
        &[
            "export",
            "--format",
            "graph-1.0.0",
            "--out",
            own.to_str().unwrap(),
        ],
    );
    assert!(out.status.success(), "{}", text(&out));

    for (name, format) in [("first", "one"), ("second", "two")] {
        script(
            &sandbox.path(&format!("{name}.sh")),
            &format!(
                "cp \"$1\" {}",
                sandbox.path(&format!("{format}.seen")).display()
            ),
        );
    }
    let sources = json!([
        {"name": "ogv", "format": "stack-1.0.0", "path": fixture()},
        {"name": "mine", "format": "graph-1.0.0", "path": own},
    ]);
    for (active, viewer, format, seen) in [
        ("ogv", "first.sh", "scene-1.0.0", "one.seen"),
        ("mine", "second.sh", "graph-1.0.0", "two.seen"),
    ] {
        configure(
            &sandbox,
            json!({"sources": sources, "active": active, "viewer": {
                "format": format,
                "command": [sandbox.path(viewer), "{file}"],
                "url": "http://localhost:5173/",
            }}),
        );
        let shown = ok(&sandbox, &["view", "--json"]);
        assert_eq!(shown["source"]["name"], active);
        assert_eq!(shown["format"], format);
        assert_eq!(shown["url"], "http://localhost:5173/");
        let seen: Value =
            serde_json::from_slice(&std::fs::read(sandbox.path(seen)).unwrap()).unwrap();
        let key = if format == "scene-1.0.0" {
            "nodes"
        } else {
            "concepts"
        };
        assert_eq!(
            seen[key].as_array().unwrap().len() as u64,
            shown["concepts"].as_u64().unwrap()
        );
    }

    // `--source` and `--format` override the configuration's choice.
    let all = ok(
        &sandbox,
        &[
            "export",
            "--source",
            "ogv",
            "--format",
            "scene-1.0.0",
            "--all-tiers",
            "--json",
        ],
    );
    assert_eq!(all["concepts"], 40);
    assert_eq!(all["relations"], 67);
    assert_eq!(all["document"]["nodes"].as_array().unwrap().len(), 40);
}

#[test]
fn diff_names_changes_and_records_what_was_read() {
    let sandbox = Sandbox::new();
    let copy = sandbox.path("stack.json");
    std::fs::copy(fixture(), &copy).unwrap();
    configure(
        &sandbox,
        json!({"sources": [{"name": "ogv", "format": "stack-1.0.0", "path": copy}]}),
    );
    let first = ok(&sandbox, &["diff", "ogv", "ogv", "--json"]);
    assert_eq!(first["diff"]["relabelled"], json!([]));
    let was = first["new"]["sha256"].as_str().unwrap().to_owned();
    assert!(was.starts_with("sha256:"));

    let mut stack: Value = serde_json::from_slice(&std::fs::read(&copy).unwrap()).unwrap();
    stack["stack"]["tier3Domains"][0]["nodes"][0]["label"] = "renamed".into();
    std::fs::write(&copy, stack.to_string()).unwrap();
    let after = ok(&sandbox, &["diff", "builtin", "ogv", "--json"]);
    assert_eq!(after["new"]["previous_sha256"], was.as_str());
    assert!(!after["diff"]["added"].as_array().unwrap().is_empty());
    assert!(after["diff"]["upper_tier_changes"].as_u64().unwrap() > 0);

    let shown = text(&run(&sandbox, &["diff", "builtin", "ogv"]));
    assert!(shown.contains("added "), "{shown}");
    assert!(!shown.to_lowercase().contains("bfo"), "{shown}");
}

#[test]
fn errors_name_the_problem() {
    let sandbox = Sandbox::new();
    for (args, expected) in [
        (&["export", "--format", "svg"][..], "graph-1.0.0"),
        (&["export", "--source", "nope"][..], "builtin"),
    ] {
        let out = run(&sandbox, args);
        assert!(!out.status.success());
        assert!(text(&out).contains(expected), "{}", text(&out));
    }
}
