//! Plan 04, TC-08: hostile stdin ends in the fail policy, never in a crash.

#[path = "../support/mod.rs"]
mod support;

use support::{allow, text, Sandbox};

#[test]
fn hostile_input_gets_the_fallback_result() {
    let sandbox = Sandbox::new();
    let ws = sandbox.repo("ws");
    let seen = sandbox.fake_daemon(allow());
    let home = sandbox.mcli_home();
    let args = [
        "hook",
        "--home",
        home.to_str().unwrap(),
        "ai:claude-code:pre",
    ];
    let deep = "[".repeat(100_000);
    let huge = vec![b'a'; 20 * 1024 * 1024];
    let cases: [&[u8]; 9] = [
        b"",
        b"{",
        b"\xff\xfe\x00",
        b"null",
        b"[]",
        b"{\"hook_event_name\": \"PreToolUse\"}",
        b"{\"hook_event_name\": \"Nope\", \"tool_name\": \"x\", \"tool_input\": {}, \"cwd\": \"/\"}",
        deep.as_bytes(),
        &huge,
    ];
    for critical in [false, true] {
        if critical {
            sandbox.critical(&ws);
        }
        for input in cases {
            let out = sandbox.mcli(&ws, &args, input);
            let expected = if critical { 2 } else { 0 };
            assert_eq!(out.status.code(), Some(expected), "{}", text(&out));
            assert!(text(&out).contains("no rule was checked"), "{}", text(&out));
            assert!(!text(&out).contains("panicked"), "{}", text(&out));
        }
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn an_unknown_hook_event_name_blocks() {
    let sandbox = Sandbox::new();
    // Claude Code reads exit 2 as "block"; a typo in a config must not allow.
    let out = sandbox.mcli(&sandbox.home(), &["hook", "ai:nobody:pre"], b"{}");
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

/// Against the real daemon: what it refuses is not mistaken for an outage.
#[test]
fn the_real_daemon_allows_refuses_outside_paths_and_oversize_bodies() {
    let sandbox = Sandbox::new();
    let ws = sandbox.repo("ws");
    let start = sandbox.mcli(&ws, &["agent", "start"], b"");
    assert!(start.status.success(), "{}", text(&start));
    let home = sandbox.mcli_home();
    let args = [
        "hook",
        "--home",
        home.to_str().unwrap(),
        "ai:claude-code:pre",
    ];
    let write = |path: &std::path::Path, content: String| {
        let input = serde_json::json!({
            "hook_event_name": "PreToolUse", "cwd": ws, "tool_name": "Write",
            "tool_input": {"file_path": path, "content": content},
        });
        sandbox.mcli(&ws, &args, input.to_string().as_bytes())
    };

    let fine = write(&ws.join("a"), "x".into());
    assert!(
        fine.status.success() && text(&fine).is_empty(),
        "{}",
        text(&fine)
    );
    for (path, content, why) in [
        (
            sandbox.path("elsewhere"),
            "x".to_string(),
            "outside the workspace",
        ),
        (ws.join("big"), "x".repeat(9 * 1024 * 1024), "413"),
    ] {
        let out = write(&path, content.clone());
        assert!(out.status.success(), "{}", text(&out));
        assert!(
            text(&out).contains("refused") && text(&out).contains(why),
            "{}",
            text(&out)
        );
        sandbox.critical(&ws);
        assert_eq!(write(&path, content).status.code(), Some(2));
        std::fs::remove_file(home.join("policy-fallback.json")).unwrap();
    }
}
