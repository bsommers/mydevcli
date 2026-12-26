//! `mcli patch apply` and the patches hooks save: tampering, escapes, bounds.

#[path = "../support/mod.rs"]
mod support;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::{response, text, write, Sandbox};

const OLD: &str = "one\n";

/// A sandbox whose daemon denies with a patch to `target`, set per call.
struct World {
    sandbox: Sandbox,
    repo: PathBuf,
    target: Arc<Mutex<String>>,
}

impl World {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        let target = Arc::new(Mutex::new("a.txt".to_owned()));
        let named = target.clone();
        sandbox.fake_daemon(Arc::new(move |_| {
            let name = named.lock().unwrap().clone();
            let sha: String = Sha256::digest(OLD)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let mut answer = response("deny", json!([]));
            answer["patch"] = json!({
                "unified_diff": format!("--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-one\n+two\n"),
                "base_sha256": sha,
            });
            (200, answer)
        }));
        let repo = sandbox.repo("r");
        write(&repo.join("a.txt"), OLD);
        sandbox.git_ok(&repo, &["add", "-A"]);
        Self {
            sandbox,
            repo,
            target,
        }
    }

    fn hook(&self, target: &str) -> Output {
        *self.target.lock().unwrap() = target.to_owned();
        self.sandbox
            .mcli(&self.repo, &["hook", "git:pre-commit"], b"")
    }

    /// Runs the hook and returns the id it printed.
    fn offered(&self, target: &str) -> String {
        let out = self.hook(target);
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        let said = text(&out);
        let (_, rest) = said.split_once("mcli patch apply ").expect(&said);
        rest.split_whitespace().next().unwrap().to_owned()
    }

    fn apply(&self, id: &str) -> Output {
        self.sandbox
            .mcli(self.sandbox.dir.path(), &["patch", "apply", id], b"")
    }

    fn saved(&self, id: &str) -> PathBuf {
        self.sandbox.mcli_home().join(format!("patches/{id}.json"))
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn refused(out: &Output, why: &str) {
    assert_eq!(out.status.code(), Some(1), "{}", text(out));
    assert!(text(out).contains(why), "{why}: {}", text(out));
}

#[test]
fn a_tampered_patch_is_refused() {
    let world = World::new();
    let id = world.offered("a.txt");
    let saved = world.saved(&id);
    let changed = read(&saved).replace("+two", "+evil");
    std::fs::write(&saved, changed).unwrap();
    refused(&world.apply(&id), "changed after it was saved");

    // Nor is a record swapped in through a link.
    let other = world.offered("b.txt");
    std::fs::remove_file(&saved).unwrap();
    symlink(world.saved(&other), &saved).unwrap();
    refused(&world.apply(&id), "changed after it was saved");
    for bad in ["../../x", "0123456789abcdeF", ""] {
        refused(&world.apply(bad), "not a patch id");
    }
    refused(&world.apply("0000000000000000"), "there is no patch");
    assert_eq!(read(&world.repo.join("a.txt")), OLD);
}

#[test]
fn a_patch_cannot_leave_the_workspace() {
    let world = World::new();
    let outside = world.sandbox.path("outside.txt");
    write(&outside, OLD);
    symlink(&outside, world.repo.join("link.txt")).unwrap();
    for target in ["../outside.txt", "link.txt", ".git/config"] {
        let id = world.offered(target);
        refused(&world.apply(&id), "patch refused");
    }
    assert_eq!(read(&outside), OLD);
}

#[test]
fn the_number_of_saved_patches_is_bounded() {
    let world = World::new();
    let ids: Vec<String> = (0..70)
        .map(|i| world.offered(&format!("{i}.txt")))
        .collect();
    let dir = world.sandbox.mcli_home().join("patches");
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 64);
    assert!(world.saved(ids.last().unwrap()).exists());
}

#[test]
fn a_patch_that_cannot_be_saved_leaves_the_decision_alone() {
    let world = World::new();
    write(&world.sandbox.mcli_home().join("patches"), "in the way");
    let out = world.hook("a.txt");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let said = text(&out);
    assert!(
        said.contains("could not be saved") && said.contains("+two"),
        "{said}"
    );
    assert!(!said.contains("mcli patch apply"), "{said}");

    let input: Value = json!({
        "cwd": world.repo, "hook_event_name": "PostToolUse", "tool_name": "Write",
        "tool_input": {"file_path": world.repo.join("a.txt"), "content": OLD},
    });
    let hook = ["hook", "ai:claude-code:post"];
    let out = world
        .sandbox
        .mcli(&world.repo, &hook, input.to_string().as_bytes());
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}
