//! Plan 24: `commit` and `push` through the real binary, with real git and a
//! stand-in daemon.

#[path = "../support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use mcli_contracts::{parse, Kind};
use serde_json::Value;
use support::{allow, answering, script, snapshot, text, write, Sandbox};

fn mcli(sandbox: &Sandbox, repo: &Path, args: &[&str]) -> Output {
    sandbox.mcli(repo, args, b"")
}

fn envelope(out: &Output) -> Value {
    parse(Kind::VerbResult, &out.stdout).unwrap_or_else(|e| panic!("{e:?}: {}", text(out)));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn head(sandbox: &Sandbox, repo: &Path) -> String {
    sandbox.git_ok(repo, &["rev-parse", "HEAD"])
}

/// A repo with one commit, pushed to a bare `origin`, and `b.rs` staged.
fn cloned(sandbox: &Sandbox) -> (PathBuf, PathBuf) {
    let remote = sandbox.path("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    sandbox.git_ok(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let repo = sandbox.repo("r");
    write(&repo.join("a.rs"), "a");
    sandbox.git_ok(&repo, &["add", "-A"]);
    sandbox.git_ok(&repo, &["commit", "-qm", "a"]);
    sandbox.git_ok(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    sandbox.git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);
    write(&repo.join("b.rs"), "b");
    sandbox.git_ok(&repo, &["add", "b.rs"]);
    (repo, remote)
}

// 24-TC-06
#[test]
fn commit_takes_the_index_and_nothing_else() {
    let sandbox = Sandbox::new();
    let (repo, _) = cloned(&sandbox);
    write(&repo.join("a.rs"), "not staged");
    write(&repo.join("new.rs"), "untracked");
    sandbox.fake_daemon(allow());

    let out = mcli(&sandbox, &repo, &["commit", "-m", "- b", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["actions"][0]["action"], "committed");
    assert_eq!(result["actions"][1]["detail"], "added b.rs");
    let files = sandbox.git_ok(&repo, &["show", "--name-only", "--format=%s"]);
    assert_eq!(files, "- b\n\nb.rs\n");
    let status = sandbox.git_ok(&repo, &["status", "--porcelain"]);
    assert_eq!(status, " M a.rs\n?? new.rs\n");

    let out = mcli(&sandbox, &repo, &["commit", "-m", "again"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("nothing is staged"), "{}", text(&out));
}

#[test]
fn a_message_file_is_named_from_where_the_command_runs() {
    let sandbox = Sandbox::new();
    let (repo, _) = cloned(&sandbox);
    write(&repo.join("sub/msg"), "from a file");
    sandbox.fake_daemon(allow());
    let out = mcli(&sandbox, &repo.join("sub"), &["commit", "-F", "msg"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let subject = sandbox.git_ok(&repo, &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "from a file\n");
}

// 24-TC-06
#[test]
fn a_rejecting_hook_blocks_and_nothing_changes() {
    let sandbox = Sandbox::new();
    let (repo, _) = cloned(&sandbox);
    script(
        &repo.join(".git/hooks/pre-commit"),
        "echo hook says no; exit 1",
    );
    sandbox.fake_daemon(allow());
    let before = head(&sandbox, &repo);

    let out = mcli(&sandbox, &repo, &["commit", "-m", "m", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    // The hook's words reach the user, and stdout stays one document.
    assert_eq!(envelope(&out)["outcome"], "error");
    assert!(text(&out).contains("hook says no"), "{}", text(&out));
    assert_eq!(head(&sandbox, &repo), before);
    let status = sandbox.git_ok(&repo, &["status", "--porcelain"]);
    assert_eq!(status, "A  b.rs\n");
}

#[test]
fn a_finding_stops_both_before_git_writes() {
    let sandbox = Sandbox::new();
    let (repo, remote) = cloned(&sandbox);
    sandbox.git_ok(&repo, &["commit", "-qm", "b"]);
    write(&repo.join("c.rs"), "c");
    sandbox.git_ok(&repo, &["add", "c.rs"]);
    // Neither hook would be reached.
    for hook in ["pre-commit", "pre-push"] {
        script(&repo.join(".git/hooks").join(hook), "touch ran");
    }
    let seen = sandbox.fake_daemon(answering("deny", "no"));
    let before = (snapshot(&repo), snapshot(&remote));

    for args in [&["commit", "-m", "c"][..], &["push"]] {
        let out = mcli(&sandbox, &repo, args);
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert!(text(&out).contains("r1: no"), "{}", text(&out));
        assert!(text(&out).ends_with("blocked\n"), "{}", text(&out));
    }
    assert_eq!((snapshot(&repo), snapshot(&remote)), before);
    // `push` asked about what the remote lacks.
    let asked = seen.lock().unwrap()[1].clone();
    assert_eq!(asked["trigger"], "git:pre-push");
    assert_eq!(asked["payload"]["staged"][0]["path"], "b.rs");
    assert_eq!(asked["payload"]["staged"].as_array().unwrap().len(), 1);
}

// 24-TC-04
#[test]
fn dry_runs_leave_no_trace() {
    let sandbox = Sandbox::new();
    let (repo, remote) = cloned(&sandbox);
    sandbox.git_ok(&repo, &["commit", "-qm", "b"]);
    write(&repo.join("c.rs"), "c");
    sandbox.git_ok(&repo, &["add", "c.rs"]);
    for hook in ["pre-commit", "pre-push"] {
        script(&repo.join(".git/hooks").join(hook), "touch ran");
    }
    sandbox.fake_daemon(allow());
    let before = (snapshot(&repo), snapshot(&remote));

    let out = mcli(&sandbox, &repo, &["commit", "--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(envelope(&out)["actions"][0]["action"], "would-commit");
    let out = mcli(&sandbox, &repo, &["push", "--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["actions"][0]["detail"], "main to origin");
    assert!(result["actions"][1]["detail"]
        .as_str()
        .unwrap()
        .ends_with(" b"));
    assert_eq!((snapshot(&repo), snapshot(&remote)), before);
}

#[test]
fn push_sends_the_branch_and_no_tags() {
    let sandbox = Sandbox::new();
    let (repo, remote) = cloned(&sandbox);
    sandbox.git_ok(&repo, &["commit", "-qm", "b"]);
    sandbox.git_ok(&repo, &["tag", "-a", "v1", "-m", "v1"]);
    sandbox.git_ok(&repo, &["config", "push.followTags", "true"]);
    sandbox.git_ok(&repo, &["branch", "other"]);
    sandbox.fake_daemon(allow());

    let out = mcli(&sandbox, &repo, &["push", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(envelope(&out)["actions"][0]["action"], "pushed");
    assert_eq!(head(&sandbox, &remote), head(&sandbox, &repo));
    let refs = sandbox.git_ok(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main\n");

    // A named branch with no upstream goes to `origin` under its own name.
    let out = mcli(&sandbox, &repo, &["push", "origin", "other"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    sandbox.git_ok(&remote, &["rev-parse", "refs/heads/other"]);
    let out = mcli(&sandbox, &repo, &["push"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}

// 24-TC-01
#[test]
fn usage_errors() {
    let sandbox = Sandbox::new();
    let (repo, _) = cloned(&sandbox);
    for bad in [
        // No terminal and no message: there is no one to ask.
        &["commit"][..],
        &["commit", "--json"],
        &["commit", "-m", "m", "-F", "f"],
        &["commit", "--amend", "-m", "m"],
        &["commit", "-a", "-m", "m"],
        &["commit", "--no-verify", "-m", "m"],
        &["push", "--force"],
        &["push", "-f"],
        &["push", "--tags"],
        &["push", "origin", "main", "extra"],
    ] {
        let out = mcli(&sandbox, &repo, bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out));
    }
}
