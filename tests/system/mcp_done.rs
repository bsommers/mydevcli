//! Plan 09, "Done when": an assistant injects the golden pattern, the lock
//! records it, and the hooks pass on the result.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mcp/process.rs"]
mod process;
#[path = "../support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use inject::{install, GOLDEN, PARAMS};
use process::{call, connect, Agent};
use serde_json::{json, Value};
use support::{text, Sandbox};

#[tokio::test(flavor = "multi_thread")]
async fn the_golden_pattern_injected_over_mcp_is_locked_and_passes_the_hooks() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let world = packs::World::new();
    install(
        &world,
        &sandbox.mcli_home(),
        &[("golden/service", GOLDEN, Some(PARAMS))],
    );
    let repo = sandbox.repo("shop");
    let booted = sandbox.mcli(&repo, &["bootstrap", "--surface", "git"], b"");
    assert!(booted.status.success(), "{}", text(&booted));

    let client = connect(sandbox, &repo, &[]).await;
    let answer = call(
        &client,
        "inject_pattern",
        json!({"pattern_id": "golden/service", "params": {"name": "orders"}}),
    )
    .await;
    assert_ne!(answer["isError"], true, "{answer}");
    let answer = &answer["structuredContent"];
    assert_eq!(answer["applied"], true);
    assert_eq!(answer["degraded"], json!([]), "{answer}");
    client.cancel().await.unwrap();

    let lock: Value =
        serde_json::from_slice(&std::fs::read(repo.join("mcli.lock")).unwrap()).unwrap();
    assert_eq!(lock["injected"][0]["pattern_id"], "golden/service");
    let files: Vec<_> = lock["injected"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(files, ["README.md", "src/orders.rs"]);

    // The assistant hook on each file as written, then git's on the commit.
    for file in &files {
        let input = json!({
            "session_id": "s", "cwd": repo, "hook_event_name": "PreToolUse",
            "tool_name": "Write",
            "tool_input": {"file_path": repo.join(file),
                "content": std::fs::read_to_string(repo.join(file)).unwrap()},
        });
        let out = sandbox.mcli(
            &repo,
            &["hook", "ai:claude-code:pre"],
            input.to_string().as_bytes(),
        );
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
        assert!(!text(&out).contains("\"deny\""), "{}", text(&out));
    }
    sandbox.git_ok(&repo, &["add", "-A"]);
    sandbox.git_ok(&repo, &["commit", "-q", "-m", "scaffold"]);

    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let out = sandbox.mcli(&repo, &["lineage", "src/orders.rs", "--json"], b"");
        let answer = String::from_utf8_lossy(&out.stdout).into_owned();
        if answer.contains("urn:mcli:pattern:golden/service") {
            break;
        }
        assert!(Instant::now() < until, "{answer}");
        std::thread::sleep(Duration::from_millis(100));
    }
}
