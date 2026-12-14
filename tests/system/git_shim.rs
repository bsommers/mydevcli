//! Plan 04: real git, real hooks, a stand-in daemon.

#[path = "../support/mod.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};
use support::{allow, answering, response, script, text, write, Sandbox};

fn install(sandbox: &Sandbox) {
    let out = sandbox.mcli(&sandbox.home(), &["bootstrap", "--surface", "git"], b"");
    assert!(out.status.success(), "{}", text(&out));
}

fn commit(sandbox: &Sandbox, repo: &Path, file: &str) -> std::process::Output {
    write(&repo.join(file), &format!("{file}\n"));
    sandbox.git_ok(repo, &["add", "-A"]);
    sandbox.git(repo, &["commit", "-qm", file])
}

/// A hook that appends its name and arguments to a log outside the repo.
fn logging(sandbox: &Sandbox, path: &Path, tag: &str) {
    let log = sandbox.path("hooks.log");
    script(path, &format!("echo \"{tag} $*\" >> '{}'", log.display()));
}

fn logged(sandbox: &Sandbox) -> String {
    std::fs::read_to_string(sandbox.path("hooks.log")).unwrap_or_default()
}

// 04-TC-01
#[test]
fn ours_runs_then_theirs_and_either_blocks() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let repo = sandbox.repo("r");
    let seen = sandbox.fake_daemon(Arc::new(|request: &Value| {
        let denied = request["payload"]["staged"]
            .as_array()
            .is_some_and(|s| s.iter().any(|f| f["path"] == "bad"));
        let decision = if denied { "deny" } else { "allow" };
        (200, response(decision, json!([])))
    }));
    logging(&sandbox, &repo.join(".git/hooks/pre-commit"), "theirs");

    let ok = commit(&sandbox, &repo, "good");
    assert!(ok.status.success(), "{}", text(&ok));
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(logged(&sandbox).matches("theirs").count(), 1);

    let ours_blocks = commit(&sandbox, &repo, "bad");
    assert!(!ours_blocks.status.success());
    assert_eq!(logged(&sandbox).matches("theirs").count(), 1, "ours first");

    sandbox.git_ok(&repo, &["rm", "-qf", "--cached", "bad"]);
    std::fs::remove_file(repo.join("bad")).unwrap();
    script(&repo.join(".git/hooks/pre-commit"), "exit 1");
    let theirs_blocks = commit(&sandbox, &repo, "other");
    assert!(!theirs_blocks.status.success(), "{}", text(&theirs_blocks));
}

// 04-TC-03
#[test]
fn a_previous_global_hooks_path_is_chained() {
    let sandbox = Sandbox::new();
    let mine = sandbox.path("user/my hooks");
    logging(&sandbox, &mine.join("pre-commit"), "global");
    logging(&sandbox, &mine.join("commit-msg"), "msg");
    sandbox.git_ok(
        &sandbox.home(),
        &[
            "config",
            "--global",
            "core.hooksPath",
            mine.to_str().unwrap(),
        ],
    );
    let before = std::fs::read(sandbox.home().join(".gitconfig")).unwrap();
    install(&sandbox);
    sandbox.fake_daemon(allow());
    let repo = sandbox.repo("r");
    // It was not running before us, so it must not start to.
    logging(&sandbox, &repo.join(".git/hooks/pre-commit"), "local");

    let out = commit(&sandbox, &repo, "a");
    assert!(out.status.success(), "{}", text(&out));
    let log = logged(&sandbox);
    assert!(
        log.contains("global") && log.contains("msg .git/COMMIT_EDITMSG"),
        "{log}"
    );
    assert!(!log.contains("local"), "{log}");

    let out = sandbox.mcli(&sandbox.home(), &["uninstall"], b"");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        std::fs::read(sandbox.home().join(".gitconfig")).unwrap(),
        before
    );
}

// 04-TC-04: `git init` fires hooks before the repository exists.
#[test]
fn a_new_repository_is_created_without_noise() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    sandbox.fake_daemon(allow());
    let repo = sandbox.path("fresh");
    std::fs::create_dir_all(&repo).unwrap();

    let out = sandbox.git(&repo, &["init", "-q", "-b", "main"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

// 04-TC-04
#[test]
fn every_other_hook_still_runs() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    sandbox.fake_daemon(allow());
    let repo = sandbox.repo("r");
    let installed = sandbox.mcli_home().join("hooks");
    let names: Vec<String> = std::fs::read_dir(&installed)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    for name in [
        "applypatch-msg",
        "pre-applypatch",
        "post-applypatch",
        "pre-commit",
        "pre-merge-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "pre-rebase",
        "post-checkout",
        "post-merge",
        "pre-push",
        "pre-receive",
        "update",
        "proc-receive",
        "post-receive",
        "post-update",
        "reference-transaction",
        "push-to-checkout",
        "pre-auto-gc",
        "post-rewrite",
        "sendemail-validate",
        "post-index-change",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} is missing");
    }
    for name in &names {
        logging(&sandbox, &repo.join(".git/hooks").join(name), name);
        // Run it as git would: from the worktree, with git's arguments.
        std::fs::remove_file(sandbox.path("hooks.log")).ok();
        let mut command = sandbox.command(installed.join(name));
        command.arg("one two").current_dir(&repo);
        let out = support::feed(command, b"");
        assert!(out.status.success(), "{name}: {}", text(&out));
        assert!(
            logged(&sandbox).contains(&format!("{name} one two")),
            "{name}"
        );
    }
}

// 04-TC-09
#[test]
fn the_staged_blob_is_checked_not_the_worktree() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let seen = sandbox.fake_daemon(allow());
    let repo = sandbox.repo("r");
    let names = ["a b.txt", "line\nbreak.txt", "ünïcode-€.txt"];
    for name in names {
        write(&repo.join(name), "staged\n");
    }
    sandbox.git_ok(&repo, &["add", "-A"]);
    for name in names {
        write(&repo.join(name), "staged\nnot staged\n");
    }
    let out = sandbox.git(&repo, &["commit", "-qm", "x"]);
    assert!(out.status.success(), "{}", text(&out));

    let requests = seen.lock().unwrap();
    assert_eq!(requests[0]["trigger"], "git:pre-commit");
    assert_eq!(requests[0]["workspace_root"], repo.to_str().unwrap());
    let staged = requests[0]["payload"]["staged"].as_array().unwrap();
    assert_eq!(staged.len(), names.len());
    for file in staged {
        assert!(names.contains(&file["path"].as_str().unwrap()), "{file}");
        assert_eq!(file["status"], "A");
        let blob = file["blob_sha"].as_str().unwrap();
        assert_eq!(
            sandbox.git_ok(&repo, &["cat-file", "blob", blob]),
            "staged\n"
        );
    }
}

#[test]
fn a_push_sends_every_blob_it_would_publish() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let seen = sandbox.fake_daemon(allow());
    let remote = sandbox.path("remote.git");
    sandbox.git_ok(
        &sandbox.home(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    let repo = sandbox.repo("r");
    sandbox.git_ok(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    commit(&sandbox, &repo, "a");
    // Added, then removed again: it is still published.
    commit(&sandbox, &repo, "secret");
    sandbox.git_ok(&repo, &["rm", "-q", "secret"]);
    sandbox.git_ok(&repo, &["commit", "-qm", "drop"]);
    logging(&sandbox, &repo.join(".git/hooks/pre-push"), "theirs");
    script(
        &repo.join(".git/hooks/pre-push"),
        &format!("cat >> '{}'", sandbox.path("hooks.log").display()),
    );

    for expected in [&["a", "secret"][..], &["b"][..]] {
        seen.lock().unwrap().clear();
        let out = sandbox.git(&repo, &["push", "-q", "origin", "main"]);
        assert!(out.status.success(), "{}", text(&out));
        let requests = seen.lock().unwrap();
        let push = requests
            .iter()
            .find(|r| r["trigger"] == "git:pre-push")
            .unwrap();
        let mut paths: Vec<&str> = push["payload"]["staged"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["status"] != "D")
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, expected);
        drop(requests);
        commit(&sandbox, &repo, "b");
    }
    // Theirs received git's ref lines too.
    assert!(
        logged(&sandbox).contains("refs/heads/main"),
        "{}",
        logged(&sandbox)
    );
}

// 04-TC-07
#[test]
fn daemon_down_warns_or_blocks_by_class() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    sandbox.keep_daemon_down();
    let standard = sandbox.repo("standard");
    let critical = sandbox.repo("critical");
    sandbox.critical(&critical);

    let out = commit(&sandbox, &standard, "a");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("no rule was checked"), "{}", text(&out));

    let out = commit(&sandbox, &critical, "a");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("not reachable"), "{}", text(&out));

    // A policy that cannot be read is not a licence.
    write(&sandbox.mcli_home().join("policy-fallback.json"), "{");
    let out = commit(&sandbox, &standard, "b");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
}

#[test]
fn a_stopped_daemon_is_started_by_the_hook() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let repo = sandbox.repo("r");
    sandbox.critical(&repo);
    // Under load a debug daemon can miss the 200 ms; the next commit finds it up.
    let mut out = commit(&sandbox, &repo, "a");
    for _ in 0..20 {
        if out.status.success() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        out = sandbox.git(&repo, &["commit", "-qm", "a"]);
    }
    assert!(out.status.success(), "{}", text(&out));
    let status = sandbox.mcli(&sandbox.home(), &["agent", "status"], b"");
    assert!(status.status.success(), "{}", text(&status));
    let log = std::fs::read_to_string(sandbox.mcli_home().join("run/agent.log")).unwrap();
    assert!(log.contains("git:pre-commit"), "{log}");
}

#[test]
fn a_refusal_names_the_reason() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let repo = sandbox.repo("r");
    sandbox.fake_daemon(Arc::new(|_| {
        let body = json!({"error": {"code": "too_large", "message": "over the size limit"}});
        (413, body)
    }));
    let out = commit(&sandbox, &repo, "a");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("over the size limit"), "{}", text(&out));
    sandbox.critical(&repo);
    let out = commit(&sandbox, &repo, "b");
    assert!(!out.status.success(), "{}", text(&out));
}

/// The real daemon refuses a request with a symlink out of the repo; that must
/// not leave the other files unchecked.
#[test]
fn an_outside_symlink_does_not_hide_the_other_files() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let repo = sandbox.repo("r");
    let seen = sandbox.fake_daemon(Arc::new(|request: &Value| {
        let staged = request["payload"]["staged"].as_array().unwrap();
        if staged.iter().any(|f| f["path"] == "out") {
            let body = json!({"error": {"code": "invalid_request", "message": "outside"}});
            (400, body)
        } else {
            (200, response("allow", json!([])))
        }
    }));
    std::os::unix::fs::symlink("/etc/hostname", repo.join("out")).unwrap();
    let out = commit(&sandbox, &repo, "a");
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("out"), "{}", text(&out));
    assert!(text(&out).contains("not checked"), "{}", text(&out));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["payload"]["staged"][0]["path"], "a");
    drop(requests);

    sandbox.critical(&repo);
    std::fs::remove_file(repo.join("out")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", repo.join("out")).unwrap();
    let out = commit(&sandbox, &repo, "b");
    assert!(!out.status.success(), "{}", text(&out));
}

#[test]
fn a_denial_is_readable_and_shows_the_patch() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let repo = sandbox.repo("r");
    sandbox.fake_daemon(answering("deny", "do not \u{1b}[31m ship this"));
    let out = commit(&sandbox, &repo, "a");
    assert!(!out.status.success());
    assert!(text(&out).contains("r1") && text(&out).contains("ship this"));
    assert!(!out.stderr.contains(&0x1b), "terminal escapes are stripped");
    let index = sandbox.git_ok(&repo, &["diff", "--cached", "--name-only"]);
    assert_eq!(index, "a\n", "the index is untouched (G8)");
}

#[test]
fn a_worktree_named_by_git_dir_is_the_workspace() {
    let sandbox = Sandbox::new();
    install(&sandbox);
    let seen = sandbox.fake_daemon(allow());
    // The worktree has no `.git` of its own, inside a repository that does.
    let outer = sandbox.repo("outer");
    let tree = outer.join("tree");
    write(&tree.join("a"), "x\n");
    let bare = sandbox.path("g.git");
    sandbox.git_ok(&outer, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    let git_dir = format!("--git-dir={}", bare.display());
    let work_tree = format!("--work-tree={}", tree.display());
    for args in [&["add", "a"][..], &["commit", "-qm", "x"][..]] {
        let mut all = vec![git_dir.as_str(), work_tree.as_str()];
        all.extend_from_slice(args);
        sandbox.git_ok(&tree, &all);
    }
    let requests = seen.lock().unwrap();
    assert_eq!(requests[0]["workspace_root"], tree.to_str().unwrap());
}
