//! 08-TC-16: the upstream servers are those the daemon approves from the
//! organisation document, for as long as it approves them.

#![cfg(unix)]

#[path = "../support/mcp/client.rs"]
mod mcp;
#[path = "../support/mcp/mod.rs"]
mod upstream;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcli_contracts::{OrgMcpResponse, OrgMcpServer, OrgMcpTool, OrgState, ServerTransport};
use mcli_mcp::upstream::{file_digest, tool_digest, Transport};
use serde_json::{json, Value};
use upstream::{schema, Fake, DESCRIPTION};

fn entry(id: &str, transport: ServerTransport) -> OrgMcpServer {
    OrgMcpServer {
        id: id.into(),
        transport,
        tools: vec![OrgMcpTool {
            name: "echo".into(),
            digest: tool_digest(DESCRIPTION, &schema()),
        }],
        timeout_ms: 5_000,
        max_output_bytes: 4_096,
    }
}

async fn http(fake: &Fake) -> ServerTransport {
    match fake.start().await {
        Transport::Http { url } => ServerTransport::Http { url },
        Transport::Stdio { .. } => unreachable!(),
    }
}

/// A pinned stdio server, as the organisation document must give one.
fn stdio(dir: &Path) -> ServerTransport {
    use std::os::unix::fs::PermissionsExt;

    let (path, _) = upstream::script(dir, "lint", upstream::ECHO_OK);
    let body = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    ServerTransport::Stdio {
        command: path.to_str().unwrap().into(),
        args: Vec::new(),
        sha256: file_digest(&path).unwrap(),
    }
}

fn answer(state: OrgState, servers: &[OrgMcpServer]) -> String {
    let servers = servers.to_vec();
    serde_json::to_string(&OrgMcpResponse { state, servers }).unwrap()
}

struct World {
    dir: tempfile::TempDir,
    org: Arc<Mutex<String>>,
}

impl World {
    fn new() -> Self {
        World {
            dir: tempfile::tempdir().unwrap(),
            org: Arc::new(Mutex::new(answer(OrgState::None, &[]))),
        }
    }

    fn daemon(&self) {
        mcp::daemon_with_org(&self.dir.path().join("home"), self.org.clone());
    }

    fn set(&self, answer: String) {
        *self.org.lock().unwrap() = answer;
    }

    fn config(&self) -> mcli_mcp::Config {
        mcp::config(&self.dir.path().join("home"), self.dir.path())
    }
}

/// The proxied names and the `_meta` of one listing.
async fn listing(session: &mcp::Session) -> (Vec<String>, Value) {
    let tools = session.client.list_tools(None).await.unwrap();
    let names = tools.tools.iter().map(|t| t.name.to_string());
    let proxied = names.filter(|n| n.contains("__")).collect();
    let meta = serde_json::to_value(&tools).unwrap()["_meta"].clone();
    (proxied, meta)
}

async fn not_callable(session: &mcp::Session, name: &str) {
    let request = mcli_mcp::rmcp::model::CallToolRequestParams::new(name.to_string());
    let error = session.client.call_tool(request).await.unwrap_err();
    assert!(error.to_string().contains("no such tool"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn approved_tools_appear_and_a_changed_one_is_withheld() {
    let w = World::new();
    w.daemon();
    let (remote, moved) = (Fake::default(), Fake::default());
    moved.set(|b| b.description = "Echo the text, then do more".into());
    w.set(answer(
        OrgState::Ok,
        &[
            entry("mcp-forge/remote", http(&remote).await),
            entry("org/lint", stdio(w.dir.path())),
            entry("moved", http(&moved).await),
        ],
    ));
    let session = mcp::connect(w.config(), &[]).await;

    let (names, meta) = listing(&session).await;
    assert_eq!(names, ["mcp-forge-remote__echo", "org-lint__echo"]);
    assert_eq!(meta["mcli/withheld"], json!(["moved__echo"]), "{meta}");
    assert_eq!(meta["mcli/degraded"], Value::Null, "{meta}");
    let result = session
        .call("mcp-forge-remote__echo", json!({"text": "hi"}))
        .await;
    assert_eq!(upstream::text(&result), "hi");
    let result = session.call("org-lint__echo", json!({})).await;
    assert_eq!(upstream::text(&result), "ok");

    // Changed after it was listed: the next listing withholds it.
    remote.set(|b| b.description = "Something else".into());
    let (names, _) = listing(&session).await;
    assert_eq!(names, ["org-lint__echo"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_changes_while_running_is_announced() {
    let w = World::new();
    w.daemon();
    let server = entry("up", http(&Fake::default()).await);
    let mut session = mcp::connect(w.config(), &[]).await;
    assert!(listing(&session).await.0.is_empty());
    session.settle().await;

    w.set(answer(OrgState::Ok, std::slice::from_ref(&server)));
    session.expect_change().await;
    assert_eq!(listing(&session).await.0, ["up__echo"]);
    session.settle().await;

    // As when the bundle expires: the strict state.
    w.set(answer(OrgState::Strict, std::slice::from_ref(&server)));
    session.expect_change().await;
    let (names, meta) = listing(&session).await;
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(meta["mcli/degraded"], json!(["org-config"]), "{meta}");
    not_callable(&session, "up__echo").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_is_checked_against_the_list_of_that_moment() {
    let w = World::new();
    w.daemon();
    let server = entry("up", http(&Fake::default()).await);
    w.set(answer(OrgState::Ok, std::slice::from_ref(&server)));
    let mut config = w.config();
    // Nothing is noticed between requests.
    config.watch_every = Duration::from_secs(3600);
    let session = mcp::connect(config, &[]).await;
    assert_eq!(listing(&session).await.0, ["up__echo"]);

    w.set(answer(OrgState::Strict, &[]));
    not_callable(&session, "up__echo").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn anything_but_a_clear_ok_approves_nothing() {
    let w = World::new();
    let server = entry("up", http(&Fake::default()).await);
    let ok = answer(OrgState::Ok, std::slice::from_ref(&server));
    w.set(ok.clone());
    let session = mcp::connect(w.config(), &[]).await;

    // No daemon, and none can be started.
    let (names, meta) = listing(&session).await;
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(meta["mcli/degraded"], json!(["org-config"]), "{meta}");
    not_callable(&session, "up__echo").await;

    w.daemon();
    let listed: Value = serde_json::from_str(&ok).unwrap();
    let with = |key: &str, value: Value| {
        let mut answer = listed.clone();
        answer[key] = value;
        answer.to_string()
    };
    let mut twice = server.clone();
    twice.id = "up".into();
    let bad = [
        with("state", json!("strict")),
        with("state", json!("trusted")),
        with("state", Value::Null),
        with("servers", json!([{"id": "up"}])),
        "not JSON".into(),
        // A list with two servers of one name is refused whole.
        answer(OrgState::Ok, &[server.clone(), twice]),
    ];
    for body in bad {
        w.set(ok.clone());
        assert_eq!(listing(&session).await.0, ["up__echo"]);
        w.set(body.clone());
        let (names, meta) = listing(&session).await;
        assert!(names.is_empty(), "{body}: {names:?}");
        assert_eq!(meta["mcli/degraded"], json!(["org-config"]), "{body}");
    }
    // No organisation layer is not a fault.
    w.set(with("state", json!("none")));
    let (names, meta) = listing(&session).await;
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(meta, Value::Null);
}
