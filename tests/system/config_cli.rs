//! Plan 08: `mcli config` against the real daemon.

#[path = "../support/mod.rs"]
mod support;

use std::ffi::OsString;
use std::path::Path;

use mcli_agent::client;
use mcli_contracts::{Actor, HookEvalRequest, Payload, Trigger};
use mcli_core::{Decision, Env, McliHome};
use serde_json::Value;
use support::{text, write, Sandbox};

const RULE: &str = "guard/secret-file-read";

struct OneVar(OsString);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone())
    }
}

fn decide(sandbox: &Sandbox, repo: &Path) -> Decision {
    let home = McliHome::resolve(&OneVar(sandbox.mcli_home().into())).unwrap();
    let request = HookEvalRequest {
        api_version: "v1".into(),
        request_id: "r1".into(),
        trace_id: "0".repeat(32),
        trigger: Trigger::PreToolUse,
        workspace_root: repo.to_string_lossy().into_owned(),
        actor: Actor {
            surface: "claude-code".into(),
            surface_version: String::new(),
            session_id: None,
        },
        payload: Payload::ToolCall {
            tool_name: "Read".into(),
            arguments: serde_json::from_value(serde_json::json!({ "file_path": ".env" })).unwrap(),
        },
    };
    client::evaluate(&home, &request).ok().unwrap().decision
}

fn mcli(sandbox: &Sandbox, cwd: &Path, args: &[&str]) -> String {
    let out = sandbox.mcli(cwd, args, b"");
    assert!(out.status.success(), "{args:?}: {}", text(&out));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_tightened_rule_applies_to_the_next_hook_and_cannot_be_loosened() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let other = sandbox.repo("other");
    let key = format!("rules.{RULE}.mode");

    // The first call starts the daemon.
    assert_eq!(mcli(&sandbox, &repo, &["config", "get", &key]), "shadow\n");
    assert_eq!(decide(&sandbox, &repo), Decision::Allow);

    mcli(
        &sandbox,
        &repo,
        &["config", "set", "--local", &key, "enforce"],
    );
    assert_eq!(decide(&sandbox, &repo), Decision::Deny);
    let explained = mcli(&sandbox, &repo, &["config", "explain"]);
    assert!(
        explained.contains("mode=enforce (set by local)"),
        "{explained}"
    );

    let loosen = sandbox.mcli(&repo, &["config", "set", "--local", &key, "off"], b"");
    assert!(!loosen.status.success());
    assert!(text(&loosen).contains("loosen"), "{}", text(&loosen));
    assert_eq!(decide(&sandbox, &repo), Decision::Deny);

    mcli(&sandbox, &repo, &["config", "unset", &key]);
    assert_eq!(decide(&sandbox, &repo), Decision::Allow);

    // A repository tightens only itself.
    write(
        &repo.join(".mcli.yaml"),
        &format!("rules:\n  {RULE}: {{mode: enforce}}\nendpoint: https://example.invalid\n"),
    );
    assert_eq!(decide(&sandbox, &repo), Decision::Deny);
    assert_eq!(decide(&sandbox, &other), Decision::Allow);
    let json = mcli(&sandbox, &repo, &["config", "explain", "--json"]);
    let report: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["rules"][RULE]["set_by"]["mode"], "repo");
    assert_eq!(report["rejected"][0]["key"], "endpoint");
}

#[test]
fn apply_and_validate_keep_a_bad_file_out() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let file = repo.join("new.yaml");
    write(&file, "rules: [");
    for args in [["config", "apply", "-f"], ["config", "validate", "-f"]] {
        let out = sandbox.mcli(&repo, &[&args[..], &["new.yaml"]].concat(), b"");
        assert!(!out.status.success(), "{}", text(&out));
    }
    assert!(!sandbox.mcli_home().join("config.yaml").exists());

    write(&file, &format!("rules: {{{RULE}: {{mode: enforce}}}}\n"));
    mcli(&sandbox, &repo, &["config", "apply", "-f", "new.yaml"]);
    assert_eq!(mcli(&sandbox, &repo, &["config", "validate"]), "valid\n");
    // `apply` needs no agent; this starts one.
    mcli(&sandbox, &repo, &["config", "get"]);
    assert_eq!(decide(&sandbox, &repo), Decision::Deny);
}
