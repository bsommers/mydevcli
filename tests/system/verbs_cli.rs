//! Plan 24: the lifecycle verbs through the real binary, with real git and a
//! stand-in daemon.

#[path = "../support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::Arc;

use mcli_contracts::{parse, Kind};
use serde_json::{json, Value};
use support::{allow, answering, response, text, write, Sandbox};

fn check(sandbox: &Sandbox, repo: &Path, args: &[&str]) -> Output {
    sandbox.mcli(repo, &[&["check"], args].concat(), b"")
}

/// The `--json` envelope, valid against the contract.
fn envelope(out: &Output) -> Value {
    parse(Kind::VerbResult, &out.stdout).unwrap_or_else(|e| panic!("{e:?}: {}", text(out)));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn staged_paths(request: &Value) -> Vec<String> {
    let staged = request["payload"]["staged"].as_array().unwrap();
    staged
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect()
}

/// A repo with `files` staged.
fn staged(sandbox: &Sandbox, files: &[&str]) -> PathBuf {
    let repo = sandbox.repo("r");
    for file in files {
        write(&repo.join(file), file);
    }
    sandbox.git_ok(&repo, &["add", "-A"]);
    repo
}

// 24-TC-01
#[test]
fn flags_and_usage_errors() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let help = check(&sandbox, &repo, &["--help"]);
    assert_eq!(help.status.code(), Some(0));
    for flag in ["--range", "--strict", "--json"] {
        assert!(text(&help).contains(flag), "{}", text(&help));
    }
    // `check` changes nothing, so it has no dry run.
    for bad in [
        &["--dry-run"][..],
        &["--nope"],
        &["--range", "a"],
        &["--range", "a...b"],
        &["--range", "..b"],
    ] {
        let out = check(&sandbox, &repo, bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out));
    }
}

// 24-TC-03
#[test]
fn a_blocking_finding_exits_1_with_the_envelope_on_stdout() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs"]);
    sandbox.fake_daemon(answering("deny", "no\u{1b}[2J"));

    let out = check(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["verb"], "check");
    assert_eq!(result["outcome"], "blocked");
    assert_eq!(result["dry_run"], false);
    assert_eq!(result["findings"][0]["rule_id"], "r1");

    let out = check(&sandbox, &repo, &[]);
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out);
    assert!(
        said.contains("r1: no") && said.ends_with("check: blocked\n"),
        "{said}"
    );
    assert!(!said.contains('\u{1b}'), "{said:?}");
}

// 24-TC-02: what the daemon is asked is what the hook asks, and the patch it
// answers with is the one shown.
#[test]
fn check_asks_what_pre_commit_asks() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs", "sub/b.rs"]);
    let seen = sandbox.fake_daemon(Arc::new(|_: &Value| {
        let mut answer = response("patch", json!([]));
        answer["patch"] = json!({
            "unified_diff": "--- a/a.rs\n+++ b/a.rs\n",
            "base_sha256": "ab".repeat(32),
        });
        (200, answer)
    }));

    let hook = sandbox.mcli(&repo, &["hook", "git:pre-commit"], b"");
    let out = check(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let requests = seen.lock().unwrap().clone();
    for key in ["trigger", "workspace_root", "payload"] {
        assert_eq!(requests[0][key], requests[1][key], "{key}");
    }
    assert_eq!(requests[1]["actor"]["surface"], "cli");

    let action = envelope(&out)["actions"][0].clone();
    assert_eq!(action["action"], "patch-offered");
    let apply = action["detail"].as_str().unwrap();
    assert!(text(&hook).contains(apply), "{apply}: {}", text(&hook));
    let shown = check(&sandbox, &repo, &[]);
    assert!(text(&shown).contains("+++ b/a.rs"), "{}", text(&shown));
}

#[test]
fn paths_are_taken_from_where_the_command_runs() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs", "sub/b.rs", "sub/c.rs"]);
    let seen = sandbox.fake_daemon(allow());

    let out = check(&sandbox, &repo.join("sub"), &["b.rs", "../a.rs"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(text(&out), "check: pass\n");
    assert_eq!(staged_paths(&seen.lock().unwrap()[0]), ["a.rs", "sub/b.rs"]);

    for bad in ["../..", "missing.rs"] {
        let out = check(&sandbox, &repo, &[bad, "--json"]);
        assert_eq!(out.status.code(), Some(1), "{bad}: {}", text(&out));
        assert_eq!(envelope(&out)["outcome"], "error", "{bad}");
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn a_range_is_checked_as_a_push() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["base.rs"]);
    sandbox.git_ok(&repo, &["commit", "-qm", "base"]);
    for file in ["one.rs", "two.rs"] {
        write(&repo.join(file), file);
        sandbox.git_ok(&repo, &["add", "-A"]);
        sandbox.git_ok(&repo, &["commit", "-qm", file]);
    }
    let seen = sandbox.fake_daemon(allow());

    let out = check(&sandbox, &repo, &["--range", "HEAD~2..HEAD"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let request = seen.lock().unwrap()[0].clone();
    assert_eq!(request["trigger"], "git:pre-push");
    let mut paths = staged_paths(&request);
    paths.sort();
    assert_eq!(paths, ["one.rs", "two.rs"]);

    // A revision that looks like an option is a revision that does not exist.
    for range in ["--output=/x..HEAD", "nope..HEAD"] {
        let arg = format!("--range={range}");
        let out = check(&sandbox, &repo, &[&arg, "--json"]);
        assert_eq!(out.status.code(), Some(1), "{range}: {}", text(&out));
        assert_eq!(envelope(&out)["outcome"], "error", "{range}");
    }
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn outside_a_worktree_is_an_error() {
    let sandbox = Sandbox::new();
    let out = check(&sandbox, sandbox.dir.path(), &["--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(envelope(&out)["outcome"], "error");
}

// 24-TC-10
#[test]
fn with_the_agent_down_the_fail_policy_and_strict_decide() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs"]);
    sandbox.keep_daemon_down();

    let out = check(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(envelope(&out)["degraded"], json!(["agent"]));
    let strict = check(&sandbox, &repo, &["--strict"]);
    assert_eq!(strict.status.code(), Some(1), "{}", text(&strict));

    sandbox.critical(&repo);
    let out = check(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(envelope(&out)["outcome"], "blocked");
}

// `check` reads; it writes nothing in the repository (G8).
#[test]
fn the_repository_is_left_as_it_was() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs"]);
    write(&repo.join("a.rs"), "edited since");
    sandbox.fake_daemon(answering("deny", "no"));
    let before = support::snapshot(&repo);
    check(&sandbox, &repo, &[]);
    assert_eq!(support::snapshot(&repo), before);
}

fn explain(sandbox: &Sandbox, repo: &Path, args: &[&str]) -> Output {
    sandbox.mcli(repo, &[&["explain"], args].concat(), b"")
}

// The real daemon: what is explained is what it enforces.
#[test]
fn explain_shows_a_rule_in_force_and_who_set_it() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let rule = "guard/secret-file-read";
    write(
        &repo.join(".mcli.yaml"),
        &format!("rules:\n  {rule}: {{mode: enforce}}\n"),
    );

    let out = explain(&sandbox, &repo, &[rule, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["verb"], "explain");
    assert_eq!(result["outcome"], "pass");
    let explanation = &result["explanation"];
    assert_eq!(explanation["rule_id"], rule);
    assert_eq!(explanation["mode"], "enforce");
    assert_eq!(explanation["set_by"]["mode"], "repo");

    let out = explain(&sandbox, &repo, &[rule]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let said = text(&out);
    for part in [
        "mode: enforce",
        "mode set by: repo",
        "from: built into mcli",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }

    for unknown in ["no/such-rule", "a&workspace=/x"] {
        let out = explain(&sandbox, &repo, &[unknown, "--json"]);
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert_eq!(envelope(&out)["outcome"], "error");
    }
}

// 24-TC-01
#[test]
fn explain_usage_and_no_agent() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    for bad in [&[][..], &["r", "--dry-run"], &["r", "s"]] {
        let out = explain(&sandbox, &repo, bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out));
    }
    sandbox.keep_daemon_down();
    let out = explain(&sandbox, &repo, &["r", "--json"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert_eq!(envelope(&out)["outcome"], "error");
}

/// Offers, for a file asked about alone, a patch from `old` to "fixed".
fn patching(old: &'static str) -> support::Reply {
    Arc::new(move |request: &Value| {
        let paths = staged_paths(request);
        let findings: Vec<Value> = paths
            .iter()
            .map(|p| json!({"rule_id": "r1", "severity": "high", "message": "m", "path": p}))
            .collect();
        let mut answer = response("patch", json!(findings));
        if let [path] = &paths[..] {
            answer["patch"] = json!({
                "unified_diff": format!(
                    "--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-{old}\n\\ No newline at end of file\n+fixed\n\\ No newline at end of file\n"
                ),
                "base_sha256": sha256(path),
            });
        }
        (200, answer)
    })
}

/// Of the content `staged` gives a file: its own name.
fn sha256(content: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn remediate(sandbox: &Sandbox, repo: &Path, args: &[&str]) -> Output {
    sandbox.mcli(repo, &[&["remediate"], args].concat(), b"")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

// 24-TC-04, 24-TC-08: a file edited since it was staged is left alone, and the
// index is never touched.
#[test]
fn remediate_patches_only_what_still_matches() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs", "b.rs"]);
    write(&repo.join("b.rs"), "edited since");
    sandbox.fake_daemon(patching("a.rs"));
    let before = support::snapshot(&repo);

    let out = remediate(&sandbox, &repo, &["--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["actions"][0]["action"], "would-patch");
    assert_eq!(result["actions"][1]["action"], "unpatched");
    assert_eq!(support::snapshot(&repo), before);
    let shown = remediate(&sandbox, &repo, &["--dry-run"]);
    assert!(text(&shown).contains("+fixed"), "{}", text(&shown));
    assert_eq!(support::snapshot(&repo), before);

    let index = sandbox.git_ok(&repo, &["ls-files", "--stage"]);
    let out = remediate(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(envelope(&out)["actions"][0]["action"], "patched");
    assert_eq!(read(&repo.join("a.rs")), "fixed");
    assert_eq!(read(&repo.join("b.rs")), "edited since");
    assert_eq!(sandbox.git_ok(&repo, &["ls-files", "--stage"]), index);
}

#[test]
fn remediate_that_covers_everything_passes() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs"]);
    sandbox.fake_daemon(patching("a.rs"));
    let out = remediate(&sandbox, &repo, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).contains("patched: a.rs"), "{}", text(&out));
    assert!(text(&out).ends_with("remediate: done\n"), "{}", text(&out));
}

// 24-TC-01
#[test]
fn remediate_usage_and_no_agent() {
    let sandbox = Sandbox::new();
    let repo = staged(&sandbox, &["a.rs"]);
    for bad in [&["a.rs"][..], &["--strict"]] {
        let out = remediate(&sandbox, &repo, bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out));
    }
    sandbox.keep_daemon_down();
    let out = remediate(&sandbox, &repo, &["--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(envelope(&out)["degraded"], json!(["agent"]));
}
