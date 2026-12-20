//! 24-TC-08: `remediate` killed between two files leaves each one whole, old or
//! new, and the index as it was.

#[path = "../support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::{response, write, Sandbox, MCLI};

#[test]
fn killed_midway_each_file_is_old_or_new() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    for file in ["a.rs", "b.rs"] {
        write(&repo.join(file), "old\n");
    }
    sandbox.git_ok(&repo, &["add", "-A"]);
    let index = sandbox.git_ok(&repo, &["ls-files", "--stage"]);

    sandbox.fake_daemon(Arc::new(|request: &Value| {
        let staged = request["payload"]["staged"].as_array().unwrap();
        let paths: Vec<&str> = staged.iter().map(|f| f["path"].as_str().unwrap()).collect();
        let findings: Vec<Value> = paths
            .iter()
            .map(|p| json!({"rule_id": "r1", "severity": "high", "message": "m", "path": p}))
            .collect();
        let mut answer = response("patch", json!(findings));
        if let [path] = paths[..] {
            // Never answered in time: the command is killed while it waits.
            if path == "b.rs" {
                std::thread::sleep(Duration::from_secs(20));
            }
            let sha: String = Sha256::digest(b"old\n")
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            answer["patch"] = json!({
                "unified_diff": format!("--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-old\n+new\n"),
                "base_sha256": sha,
            });
        }
        (200, answer)
    }));

    let mut command = sandbox.command(MCLI);
    command.arg("remediate").current_dir(&repo);
    let mut child = command.spawn().unwrap();
    let read = |name: &str| std::fs::read_to_string(repo.join(name)).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while read("a.rs") != "new\n" {
        assert!(Instant::now() < until, "the first file was never patched");
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();

    assert_eq!(read("b.rs"), "old\n");
    assert_eq!(sandbox.git_ok(&repo, &["ls-files", "--stage"]), index);
    let left = sandbox.git_ok(&repo, &["ls-files", "--others"]);
    assert_eq!(left, "");
}
