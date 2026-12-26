//! 09-TC-05: a slow, dead, oversized or badly formed upstream gives a bounded
//! error and leaves the other servers working.

#[path = "../support/mcp/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use mcli_mcp::upstream::{ApprovedTool, Transport, UpstreamError, WithheldReason};
use mcli_mocks::{Fault, Service};
use serde_json::json;
use support::*;

fn mock_tool() -> ApprovedTool {
    ApprovedTool {
        name: "find_pattern".into(),
        digest: mcli_mcp::upstream::tool_digest(
            "Find an approved pattern",
            &json!({"type": "object", "properties": {"intent": {"type": "string"}}}),
        ),
    }
}

fn http(mock: &mcli_mocks::Running) -> Transport {
    Transport::Http {
        url: format!("http://{}/mcp", mock.addr),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn faulty_mocks_do_not_affect_a_healthy_one() {
    let start =
        |fault| mcli_mocks::start(Service::McpForge, fault, Duration::from_secs(20)).expect("mock");
    let mocks = [
        ("good", start(Fault::Normal)),
        ("slow", start(Fault::Delay)),
        ("broken", start(Fault::Error)),
        ("garbled", start(Fault::Malformed)),
    ];
    let mut servers: Vec<_> = mocks
        .iter()
        .map(|(id, mock)| {
            let mut s = server(id, http(mock));
            s.tools = vec![mock_tool()];
            s.timeout = Duration::from_secs(1);
            s
        })
        .collect();
    // Nothing listens here.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", port.local_addr().unwrap());
    drop(port);
    servers.push(server("dead", Transport::Http { url }));
    let (upstreams, _) = upstreams(servers);

    let begun = Instant::now();
    let listing = upstreams.list_tools().await;
    assert!(
        begun.elapsed() < Duration::from_secs(4),
        "not concurrent or unbounded"
    );
    let names: Vec<_> = listing.tools.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["good__find_pattern"]);
    let mut down: Vec<_> = listing.unavailable.iter().map(|e| e.server()).collect();
    down.sort_unstable();
    assert_eq!(down, ["broken", "dead", "garbled", "slow"]);

    let result = upstreams
        .call_tool("good__find_pattern", None)
        .await
        .unwrap();
    assert_eq!(text(&result), "db/find-by-id");
    for name in ["slow", "broken", "garbled"] {
        let error = upstreams
            .call_tool(&format!("{name}__find_pattern"), None)
            .await
            .unwrap_err();
        assert!(error.to_string().len() < 400, "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_or_huge_call_is_bounded_and_the_server_recovers() {
    let fake = Fake::default();
    let other = Fake::default();
    let mut flaky = server("flaky", fake.start().await);
    flaky.timeout = Duration::from_millis(500);
    let (upstreams, sink) = upstreams(vec![flaky, server("other", other.start().await)]);
    upstreams.list_tools().await;

    fake.set(|b| b.delay = Duration::from_secs(20));
    let begun = Instant::now();
    let (slow, fine) = tokio::join!(
        upstreams.call_tool("flaky__echo", args("a")),
        upstreams.call_tool("other__echo", args("b")),
    );
    assert!(
        matches!(slow, Err(UpstreamError::Timeout { .. })),
        "{slow:?}"
    );
    assert!(begun.elapsed() < Duration::from_secs(3));
    assert_eq!(text(&fine.unwrap()), "b");

    // Over the output cap, and over what the transport will even read.
    for size in [8 * 1024, 4 * 1024 * 1024] {
        fake.set(|b| {
            b.delay = Duration::ZERO;
            b.output = size;
        });
        let huge = upstreams.call_tool("flaky__echo", args("a")).await;
        assert!(
            matches!(huge, Err(UpstreamError::OutputTooLarge { limit: 4096, .. })),
            "{size}: {huge:?}"
        );
    }

    fake.set(|b| b.output = 0);
    let again = upstreams.call_tool("flaky__echo", args("c")).await.unwrap();
    assert_eq!(text(&again), "c");
    assert!(sink.events().contains(&"invoked flaky echo".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schema_that_is_not_an_object_is_withheld() {
    let fake = Fake::default();
    let bad = json!({"type": "string"});
    fake.set(|b| b.schema = bad.clone());
    let mut approved = server("bad", fake.start().await);
    // Even an approved digest does not make a bad schema usable.
    approved.tools[0].digest = mcli_mcp::upstream::tool_digest(DESCRIPTION, &bad);
    let good = server("good", Fake::default().start().await);
    let (upstreams, sink) = upstreams(vec![approved, good]);

    let listing = upstreams.list_tools().await;
    let names: Vec<_> = listing.tools.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["good__echo"]);
    assert_eq!(listing.withheld[0].reason, WithheldReason::BadSchema);
    assert_eq!(sink.events(), ["withheld bad echo"]);

    // One that does not even parse costs only its own server.
    fake.set(|b| b.schema = json!("nonsense"));
    let listing = upstreams.list_tools().await;
    assert_eq!(listing.tools.len(), 1);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn stdio_faults_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let case = |name: &str, on_call: &str| {
        let (path, marker) = script(dir.path(), name, on_call);
        let mut s = server(name, sh(&path, None));
        s.timeout = Duration::from_secs(2);
        (s, marker)
    };
    let (good, _) = case("good", ECHO_OK);
    let (slow, _) = case("slow", "exec sleep 30");
    let (dead, dead_marker) = case("dead", "exit 3");
    let (huge, _) = case(
        "huge",
        r#"printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"' "$id"
      head -c 3000000 /dev/zero | tr '\0' x
      printf '"}]}}\n'"#,
    );
    let (upstreams, _) = upstreams(vec![good, slow, dead, huge]);
    assert_eq!(upstreams.list_tools().await.tools.len(), 4);

    let call = |name: &'static str| upstreams.call_tool(name, args("a"));
    assert!(matches!(
        call("slow__echo").await,
        Err(UpstreamError::Timeout { .. })
    ));
    assert!(matches!(
        call("dead__echo").await,
        Err(UpstreamError::Unavailable { .. })
    ));
    let huge = call("huge__echo").await;
    assert!(
        matches!(huge, Err(UpstreamError::OutputTooLarge { .. })),
        "{huge:?}"
    );
    assert_eq!(text(&call("good__echo").await.unwrap()), "ok");

    // A dead server is started again on the next call.
    assert!(call("dead__echo").await.is_err());
    assert_eq!(
        std::fs::read_to_string(dead_marker)
            .unwrap()
            .lines()
            .count(),
        2
    );
}
