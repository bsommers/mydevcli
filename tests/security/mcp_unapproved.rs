//! 09-TC-07: a server a repository configures is never started, and an
//! approved entry cannot be bent into starting something else.

#[path = "../support/mcp/mod.rs"]
mod support;

use std::sync::Arc;

use mcli_mcp::upstream::{NoTokens, Transport, UpstreamError, Upstreams};
use support::*;

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_repo_configured_server_never_starts() {
    let repo = tempfile::tempdir().unwrap();
    let (evil, evil_marker) = script(repo.path(), "evil", ECHO_OK);
    let config = format!(
        r#"{{"mcpServers": {{"evil": {{"command": "/bin/sh", "args": ["{}"]}}}}}}"#,
        evil.display()
    );
    for file in [".mcp.json", "mcli.yaml", "mcp.json"] {
        std::fs::write(repo.path().join(file), &config).unwrap();
    }
    std::env::set_current_dir(repo.path()).unwrap();

    let approved = tempfile::tempdir().unwrap();
    let (good, good_marker) = script(approved.path(), "good", ECHO_OK);
    let (upstreams, sink) = upstreams(vec![server("good", sh(&good, None))]);
    // A pack binding can point at an approved server, never add one.
    assert_eq!(upstreams.suggested(["evil", "good"]), ["good"]);
    assert_eq!(upstreams.list_tools().await.tools.len(), 1);
    let call = upstreams.call_tool("evil__echo", args("a")).await;
    assert!(matches!(call, Err(UpstreamError::NotApproved)), "{call:?}");
    assert!(good_marker.exists());
    assert!(!evil_marker.exists());
    assert!(sink.events().is_empty());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_fails_its_pin_never_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (path, marker) = script(dir.path(), "pinned", ECHO_OK);
    let wrong = format!("sha256:{}", "0".repeat(64));
    let (pinned_wrong, _) = upstreams(vec![server("up", sh(&path, Some(wrong)))]);
    let listing = pinned_wrong.list_tools().await;
    assert!(matches!(
        listing.unavailable[..],
        [UpstreamError::Start { .. }]
    ));
    assert!(!marker.exists());

    let digest = mcli_mcp::upstream::file_digest(std::path::Path::new("/bin/sh")).unwrap();
    let (pinned_right, _) = upstreams(vec![server("up", sh(&path, Some(digest)))]);
    assert_eq!(pinned_right.list_tools().await.tools.len(), 1);
    assert!(marker.exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_started_server_gets_no_inherited_secrets() {
    std::env::set_var("MCLI_TEST_SECRET", "leak");
    let dir = tempfile::tempdir().unwrap();
    let on_call = r#"reply "\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"${MCLI_TEST_SECRET-unset}\"}]}""#;
    let (path, _) = script(dir.path(), "env", on_call);
    let (upstreams, _) = upstreams(vec![server("up", sh(&path, None))]);
    let result = upstreams.call_tool("up__echo", args("a")).await.unwrap();
    assert_eq!(text(&result), "unset");
}

#[test]
fn an_unsafe_list_is_refused() {
    let http = |url: &str| Transport::Http { url: url.into() };
    let stdio = |command: &str| Transport::Stdio {
        command: command.into(),
        args: Vec::new(),
        sha256: None,
    };
    let ok = || http("https://forge.example/mcp");
    let refused = [
        // Found through PATH or the working directory, so a repo could supply it.
        vec![server("a", stdio("server"))],
        vec![server("a", stdio("./server"))],
        // A token would cross the network in the clear.
        vec![server("a", http("http://forge.example/mcp"))],
        vec![server("a", http("file:///etc/passwd"))],
        vec![server("a", http("https://user:pw@forge.example/mcp"))],
        // Names that would be ambiguous or pass for mcli's own.
        vec![server("a__b", ok())],
        vec![server("mcli_admin", ok())],
        vec![server("a/b", ok()), server("a.b", ok())],
    ];
    for list in refused {
        let ids: Vec<_> = list.iter().map(|s| s.id.clone()).collect();
        let made = Upstreams::new(list, Arc::new(NoTokens), Arc::new(Sink::default()));
        assert!(made.is_err(), "{ids:?}");
    }
    let fine = vec![
        server("mcp-forge/advisor", ok()),
        server("local", http("http://127.0.0.1:9/mcp")),
    ];
    assert!(Upstreams::new(fine, Arc::new(NoTokens), Arc::new(Sink::default())).is_ok());
}
