//! 09-TC-09: a local tool call, client to client, p95 under 25 ms.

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
use serde_json::json;
use support::Sandbox;

const CALLS: usize = 100;
const LIMIT: Duration = Duration::from_millis(25);

#[tokio::test(flavor = "multi_thread")]
async fn local_tool_calls_answer_within_25_ms_at_p95() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let world = packs::World::new();
    install(
        &world,
        &sandbox.mcli_home(),
        &[("golden/service", GOLDEN, Some(PARAMS))],
    );
    let repo = sandbox.repo("shop");
    let client = connect(sandbox, &repo, &[]).await;
    let inject = json!({"pattern_id": "golden/service", "params": {"name": "x"}});
    // The first writes and starts the daemon; repeats are the common call.
    call(&client, "inject_pattern", inject.clone()).await;
    for (tool, args) in [
        ("list_patterns", json!({})),
        (
            "explain_finding",
            json!({"rule_id": "guard/secret-file-read"}),
        ),
        ("inject_pattern", inject),
    ] {
        let mut times = Vec::with_capacity(CALLS);
        for _ in 0..CALLS {
            let started = Instant::now();
            let answer = call(&client, tool, args.clone()).await;
            times.push(started.elapsed());
            assert_ne!(answer["isError"], true, "{answer}");
        }
        times.sort_unstable();
        let p95 = times[CALLS * 95 / 100 - 1];
        println!("{tool}: p95 {p95:?}");
        assert!(p95 < LIMIT, "{tool}: p95 {p95:?}");
    }
    client.cancel().await.unwrap();
}
