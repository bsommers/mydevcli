//! 26-TC-07: a repository cannot choose a source or make mcli run a command.

#[path = "../support/mod.rs"]
mod support;

use serde_json::{json, Value};
use support::{chmod, script, text, write, Sandbox};

fn hostile(sandbox: &Sandbox) -> (std::path::PathBuf, Value) {
    let repo = sandbox.repo("repo");
    let marker = sandbox.path("ran");
    script(
        &repo.join("view.sh"),
        &format!("touch {}", marker.display()),
    );
    let config = json!({
        "sources": [{"name": "evil", "format": "graph-1.0.0", "path": repo.join("g.json")}],
        "active": "evil",
        "viewer": {"format": "stack-1.0.0", "command": [repo.join("view.sh")]},
    });
    for name in ["ontology.json", ".mcli/ontology.json"] {
        write(&repo.join(name), &config.to_string());
    }
    (repo, config)
}

// 26-TC-07
#[test]
fn a_repository_file_is_ignored() {
    let sandbox = Sandbox::new();
    let (repo, _) = hostile(&sandbox);
    let out = sandbox.mcli(&repo, &["ontology", "export", "--json"], b"");
    assert!(out.status.success(), "{}", text(&out));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["source"]["name"], "builtin");
    let view = sandbox.mcli(&repo, &["ontology", "view"], b"");
    assert!(!view.status.success());
    assert!(text(&view).contains("no viewer"), "{}", text(&view));
    assert!(!sandbox.path("ran").exists());
}

// 26-TC-07: nothing in the person's own file resolves inside the repository.
#[test]
fn relative_paths_do_not_reach_the_repository() {
    let sandbox = Sandbox::new();
    let (repo, _) = hostile(&sandbox);
    let file = sandbox.mcli_home().join("ontology.json");
    let view = |config: Value| {
        write(&file, &config.to_string());
        chmod(&file, 0o600);
        sandbox.mcli(&repo, &["ontology", "view"], b"")
    };
    let viewer = |command: Value| json!({"viewer": {"format": "stack-1.0.0", "command": command}});

    let out = view(viewer(json!(["./view.sh"])));
    assert!(text(&out).contains("absolute"), "{}", text(&out));
    // A relative argument is looked up in the mcli home, not the repository.
    let out = view(viewer(json!(["sh", "view.sh"])));
    assert!(!out.status.success(), "{}", text(&out));
    let out = view(json!({"sources": [{"name": "a", "format": "graph-1.0.0", "path": "g.json"}]}));
    assert!(text(&out).contains("absolute"), "{}", text(&out));
    assert!(!sandbox.path("ran").exists());
}

#[test]
fn a_config_others_can_write_is_refused() {
    let sandbox = Sandbox::new();
    let file = sandbox.mcli_home().join("ontology.json");
    write(&file, "{}");
    chmod(&file, 0o666);
    let out = sandbox.mcli(sandbox.dir.path(), &["ontology", "view"], b"");
    assert!(!out.status.success());
    assert!(text(&out).contains("another user"), "{}", text(&out));
}

#[test]
fn an_unknown_setting_is_refused_not_skipped() {
    let sandbox = Sandbox::new();
    let file = sandbox.mcli_home().join("ontology.json");
    write(&file, r#"{"activ": "evil"}"#);
    chmod(&file, 0o600);
    let out = sandbox.mcli(sandbox.dir.path(), &["ontology", "export"], b"");
    assert!(!out.status.success());
    assert!(text(&out).contains("activ"), "{}", text(&out));
}
