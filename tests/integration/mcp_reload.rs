//! 09-TC-08: the rules, the packs or an upstream change during a session. The
//! client is told, and stays connected.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/mcp/client.rs"]
mod mcp;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mcp/mod.rs"]
mod upstream;

use inject::{install, GOLDEN, PARAMS};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn a_pack_or_configuration_reload_is_announced_without_a_disconnect() {
    let world = packs::World::new();
    let home = world.path("home");
    std::fs::create_dir_all(world.path("ws/.git")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let mut session = mcp::connect(mcp::config(&home, &world.path("ws")), &[]).await;
    let list = session.ok("list_patterns", json!({})).await;
    assert_eq!(list["patterns"], json!([]));
    session.settle().await;

    install(&world, &home, &[("golden/service", GOLDEN, Some(PARAMS))]);
    session.expect_change().await;
    let list = session.ok("list_patterns", json!({})).await;
    assert_eq!(list["patterns"][0]["id"], "golden/service");
    session.settle().await;

    packs::write_private(
        &home.join("config.yaml"),
        "apiVersion: mcli/v1\nkind: Config\nrules:\n  guard/secret-file-read:\n    mode: enforce\n",
    );
    session.expect_change().await;
    let rule = session
        .ok(
            "explain_finding",
            json!({"rule_id": "guard/secret-file-read"}),
        )
        .await;
    assert_eq!(rule["mode"], "enforce");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_upstream_list_change_is_forwarded() {
    let world = packs::World::new();
    let home = world.path("home");
    mcp::daemon(&home);
    let dir = tempfile::tempdir().unwrap();
    let on_call = format!(
        "printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\"}}'; {}",
        upstream::ECHO_OK
    );
    let (path, _) = upstream::script(dir.path(), "changing", &on_call);
    let mut config = mcp::config(&home, dir.path());
    let up = upstream::server("up", upstream::sh(&path, None));
    config.upstream = mcli_mcp::Approved::Fixed(vec![up]);
    let mut session = mcp::connect(config, &[]).await;
    session.settle().await;
    session.call("up__echo", json!({"text": "a"})).await;
    session.expect_change().await;
    assert!(session.tools().await.contains(&"up__echo".to_string()));
}
