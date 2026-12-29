//! Plan 24: who runs `commit` and `push`, and what they can make git do.

#[path = "../support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use support::{allow, chmod, feed, script, text, write, Sandbox, MCLI};

fn bare(sandbox: &Sandbox) -> PathBuf {
    let remote = sandbox.path("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    sandbox.git_ok(&remote, &["init", "-q", "--bare", "-b", "main"]);
    remote
}

fn repo(sandbox: &Sandbox, remote: &Path) -> PathBuf {
    let repo = sandbox.repo("r");
    write(&repo.join("a.rs"), "a");
    sandbox.git_ok(&repo, &["add", "-A"]);
    sandbox.git_ok(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    repo
}

fn run(sandbox: &Sandbox, repo: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = sandbox.command(MCLI);
    command
        .args(args)
        .current_dir(repo)
        .envs(env.iter().copied());
    feed(command, b"")
}

// 24-TC-05
#[test]
fn a_person_and_an_assistant_get_the_same_result_and_hooks() {
    let assistant = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "session-1")];
    let odd = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "a b")];
    for (env, surface, session) in [
        (&[][..], "cli", None),
        (&assistant[..], "claude-code", Some("session-1")),
        (&odd[..], "claude-code", None),
    ] {
        let sandbox = Sandbox::new();
        let remote = bare(&sandbox);
        let repo = repo(&sandbox, &remote);
        for hook in ["pre-commit", "pre-push"] {
            script(
                &repo.join(".git/hooks").join(hook),
                &format!("echo {hook} >> .git/ran"),
            );
        }
        let seen = sandbox.fake_daemon(allow());
        for args in [&["commit", "-m", "a"][..], &["push"]] {
            let out = run(&sandbox, &repo, args, env);
            assert_eq!(out.status.code(), Some(0), "{}", text(&out));
        }
        let ran = std::fs::read_to_string(repo.join(".git/ran")).unwrap();
        assert_eq!(ran, "pre-commit\npre-push\n");
        for request in seen.lock().unwrap().iter() {
            assert_eq!(request["actor"]["surface"], surface);
            assert_eq!(request["actor"]["session_id"].as_str(), session);
        }
    }
}

// 24-TC-07: whatever is typed, git is never given a forbidden option.
#[test]
fn no_input_becomes_a_git_option() {
    let sandbox = Sandbox::new();
    let remote = bare(&sandbox);
    let repo = repo(&sandbox, &remote);
    sandbox.git_ok(&repo, &["commit", "-qm", "a"]);
    write(&repo.join("b.rs"), "b");
    sandbox.git_ok(&repo, &["add", "-A"]);
    // Git itself will not make these with `branch`, but the ref can exist.
    sandbox.git_ok(&repo, &["update-ref", "refs/heads/--force", "HEAD"]);
    sandbox.fake_daemon(allow());

    let real = String::from_utf8(
        sandbox
            .command("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let bin = sandbox.path("bin");
    let log = sandbox.path("git.log");
    script(
        &bin.join("git"),
        &format!(
            "for a in \"$@\"; do printf '%s\\n' \"$a\"; done >> '{log}'\necho >> '{log}'\nexec '{real}' \"$@\"",
            log = log.display(),
            real = real.trim(),
        ),
    );
    chmod(&bin.join("git"), 0o755);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let env = [("PATH", path.as_str())];

    let url = remote.to_str().unwrap();
    for bad in [
        &["push", url][..],
        &["push", "origin", "+main"],
        &["push", "origin", ":main"],
        &["push", "origin", "main:other"],
        &["push", "origin", "main~1"],
        &["push", "origin", "HEAD"],
        &["push", "--", "--mirror"],
        &["push", "--", "origin", "--delete"],
    ] {
        let out = run(&sandbox, &repo, bad, &env);
        assert_eq!(out.status.code(), Some(1), "{bad:?}: {}", text(&out));
    }
    for args in [
        &["push", "--", "origin", "--force"][..],
        &["commit", "--message=--amend"],
    ] {
        let out = run(&sandbox, &repo, args, &env);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", text(&out));
    }

    // The literal branch arrived, and only it.
    let refs = sandbox.git_ok(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/--force\n");
    let subject = sandbox.git_ok(&repo, &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "--amend\n");
    let logged = std::fs::read_to_string(&log).unwrap();
    let writes: Vec<Vec<&str>> = logged
        .split("\n\n")
        .map(|call| call.lines().collect::<Vec<_>>())
        .filter(|call| matches!(call.first(), Some(&"push" | &"commit")))
        .collect();
    assert_eq!(
        writes,
        [
            vec![
                "push",
                "--no-follow-tags",
                "--recurse-submodules=no",
                "--",
                "origin",
                "refs/heads/--force:refs/heads/--force",
            ],
            vec!["commit", "--message=--amend"],
        ]
    );
}

// 24-TC-05: the real daemon's record names the session and whom it acted for.
#[test]
fn provenance_names_the_assistant_and_on_whose_behalf() {
    let sandbox = Sandbox::new();
    let remote = bare(&sandbox);
    let repo = repo(&sandbox, &remote);
    let env = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "session-1")];
    let out = run(&sandbox, &repo, &["commit", "-m", "a"], &env);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));

    // Recording follows the answer.
    let mut shown = String::new();
    for _ in 0..100 {
        let out = run(&sandbox, &repo, &["telemetry", "show", "--json"], &[]);
        shown = text(&out);
        if shown.contains("claude-code") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for part in [
        "claude-code",
        "urn:mcli:agent:session:",
        "prov:actedOnBehalfOf",
        "urn:mcli:agent:developer:",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    // The session id itself is only ever hashed.
    assert!(!shown.contains("session-1"), "{shown}");
}
