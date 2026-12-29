//! Plan 04, TC-10: warm `allow`, shim start to exit, against the real daemon.

#[path = "../support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use serde_json::json;
use support::{text, write, Sandbox};

/// G2 is for an optimised build; an unoptimised one only guards against gross
/// regressions.
const BUDGET: Duration = if cfg!(debug_assertions) {
    Duration::from_millis(100)
} else {
    Duration::from_millis(10)
};
const RUNS: usize = 1000;
/// This many runs missing the daemon's own deadline fail the test. The shared
/// macOS runners stall now and then for longer than that; elsewhere none may.
const TOO_MANY: usize = if cfg!(target_os = "macos") {
    RUNS / 100 + 1
} else {
    1
};

fn p95(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    samples[samples.len() * 95 / 100]
}

#[test]
fn warm_allow_is_fast() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    for i in 0..20 {
        write(&repo.join(format!("f{i}")), "x\n");
    }
    sandbox.git_ok(&repo, &["add", "-A"]);
    let start = sandbox.mcli(&sandbox.home(), &["agent", "start"], b"");
    assert!(start.status.success(), "{}", text(&start));

    let home = sandbox.mcli_home();
    let write_200k = json!({
        "hook_event_name": "PreToolUse",
        "cwd": repo,
        "session_id": "s",
        "tool_name": "Write",
        "tool_input": {"file_path": repo.join("big.ts"), "content": "x = 1;\n".repeat(29_000)},
    })
    .to_string();
    for (event, input) in [
        ("ai:claude-code:pre", write_200k.as_str()),
        ("git:pre-commit", ""),
    ] {
        let args = ["hook", "--home", home.to_str().unwrap(), event];
        let mut misses = 0;
        let samples = (0..RUNS)
            .map(|_| {
                let began = Instant::now();
                let out = sandbox.mcli(&repo, &args, input.as_bytes());
                let took = began.elapsed();
                let said = text(&out);
                assert!(out.status.success(), "{said}");
                if said.is_empty() {
                    return took;
                }
                // A fallback may be fast, so it counts as over any budget.
                misses += 1;
                assert!(
                    said.contains("not fully checked") && misses < TOO_MANY,
                    "{event}: {misses} fallbacks: {said}"
                );
                Duration::MAX
            })
            .collect();
        let p95 = p95(samples);
        println!("{event}: p95 {p95:?}");
        assert!(p95 < BUDGET, "{event}: p95 {p95:?}, budget {BUDGET:?}");
    }
}
