//! 13-TC-02: rename, amend and rebase. A file version is its content, so it is
//! traced by that or reported as unknown.

#[path = "../support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;
use support::{feed, text, write, Sandbox};

fn assistant_writes(sandbox: &Sandbox, repo: &Path, name: &str, content: &str) {
    let file = repo.join(name);
    write(&file, content);
    let input = json!({
        "cwd": repo, "hook_event_name": "PostToolUse", "tool_name": "Write",
        "tool_input": {"file_path": file, "content": content},
    });
    let mut command = sandbox.command(support::MCLI);
    command
        .args(["hook", "ai:claude-code:post"])
        .current_dir(repo);
    let out = feed(command, input.to_string().as_bytes());
    assert!(out.status.success(), "{}", text(&out));
}

fn commit(sandbox: &Sandbox, repo: &Path, args: &[&str]) {
    sandbox.git_ok(repo, &["add", "-A"]);
    let out = sandbox.git(repo, &[&["commit", "-q"], args].concat());
    assert!(out.status.success(), "{}", text(&out));
}

fn lineage(sandbox: &Sandbox, repo: &Path, target: &str) -> String {
    let out = sandbox.mcli(repo, &["lineage", target], b"");
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Records are stored off the hook path, so wait for them.
fn traced(sandbox: &Sandbox, repo: &Path, target: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let said = lineage(sandbox, repo, target);
        if said.contains("prov:wasGeneratedBy") {
            return said;
        }
        assert!(Instant::now() < deadline, "{said}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// 13-TC-02
#[test]
fn renamed_amended_and_rebased_work_is_traced_by_content() {
    let sandbox = Sandbox::new();
    for args in [&["bootstrap", "--surface", "git"][..], &["agent", "start"]] {
        let out = sandbox.mcli(sandbox.dir.path(), args, b"");
        assert!(out.status.success(), "{}", text(&out));
    }
    let repo = sandbox.repo("r");
    write(&repo.join("base"), "base\n");
    commit(&sandbox, &repo, &["-m", "base"]);
    sandbox.git_ok(&repo, &["checkout", "-qb", "work"]);
    assistant_writes(&sandbox, &repo, "a.ts", "export const a = 1;\n");
    commit(&sandbox, &repo, &["-m", "a"]);
    traced(&sandbox, &repo, "a.ts");

    sandbox.git_ok(&repo, &["mv", "a.ts", "b.ts"]);
    commit(&sandbox, &repo, &["-m", "rename"]);
    traced(&sandbox, &repo, "b.ts");

    // A rebase makes new commit ids; the content still answers for them.
    let before = sandbox.git_ok(&repo, &["rev-parse", "HEAD~1"]);
    sandbox.git_ok(&repo, &["checkout", "-q", "main"]);
    write(&repo.join("other"), "other\n");
    commit(&sandbox, &repo, &["-m", "other"]);
    sandbox.git_ok(&repo, &["checkout", "-q", "work"]);
    sandbox.git_ok(&repo, &["rebase", "-q", "main"]);
    let after = sandbox.git_ok(&repo, &["rev-parse", "HEAD~1"]);
    assert_ne!(before, after);
    traced(&sandbox, &repo, after.trim());
    traced(&sandbox, &repo, "b.ts");

    // Amended by hand: nothing recorded this content, and nothing is made up.
    assistant_writes(&sandbox, &repo, "c.ts", "export const c = 1;\n");
    commit(&sandbox, &repo, &["-m", "c"]);
    traced(&sandbox, &repo, "c.ts");
    write(&repo.join("c.ts"), "export const c = 2; // by hand\n");
    commit(&sandbox, &repo, &["--amend", "-m", "c2"]);
    for target in ["c.ts", "HEAD"] {
        let said = lineage(&sandbox, &repo, target);
        assert!(said.contains("unknown from here"), "{said}");
        assert!(!said.contains("prov:wasGeneratedBy"), "{said}");
    }

    // A later commit of a change git saw is derived from the version before.
    write(&repo.join("b.ts"), "export const a = 3; // by hand\n");
    commit(&sandbox, &repo, &["-m", "edit"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let said = lineage(&sandbox, &repo, "b.ts");
        if said.contains("prov:wasDerivedFrom") && said.contains("prov:wasGeneratedBy") {
            break;
        }
        assert!(Instant::now() < deadline, "{said}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
