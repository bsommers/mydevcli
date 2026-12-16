//! The MCP server in process, with a real client library: local tools, the
//! proxied ones, and what is recorded of them.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/mcp/client.rs"]
mod mcp;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mcp/mod.rs"]
mod upstream;

use inject::{install, GOLDEN, PARAMS};
use serde_json::{json, Value};

struct World {
    world: packs::World,
}

impl World {
    fn new() -> Self {
        let world = packs::World::new();
        install(
            &world,
            &world.path("home"),
            &[("golden/service", GOLDEN, Some(PARAMS))],
        );
        std::fs::create_dir_all(world.path("ws/.git")).unwrap();
        World { world }
    }

    fn config(&self) -> mcli_mcp::Config {
        mcp::config(&self.world.path("home"), &self.world.path("ws"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_local_tools_list_explain_and_hide_admin() {
    let w = World::new();
    let session = mcp::connect(w.config(), &[]).await;
    assert_eq!(
        session.tools().await,
        ["explain_finding", "inject_pattern", "list_patterns"]
    );
    let list = session.ok("list_patterns", json!({})).await;
    assert_eq!(list["patterns"][0]["id"], "golden/service");
    assert_eq!(list["patterns"][0]["params"]["name"]["required"], true);

    let rule = session
        .ok(
            "explain_finding",
            json!({"rule_id": "guard/secret-file-read"}),
        )
        .await;
    assert_eq!(rule["rule_id"], "guard/secret-file-read");
    assert_eq!(rule["mode"], "shadow");
    assert!(session
        .refused("explain_finding", json!({"rule_id": "no/such"}))
        .await
        .contains("no rule"));
    // Admin tools do not exist unless the person who configured the server asked.
    let request = mcli_mcp::rmcp::model::CallToolRequestParams::new("mcli_admin_config_set");
    assert!(session.client.call_tool(request).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_injection_is_recorded_once_and_a_lost_record_is_said() {
    let w = World::new();
    let seen = mcp::daemon(&w.world.path("home"));
    let session = mcp::connect(w.config(), &[]).await;
    let call = json!({"pattern_id": "golden/service", "params": {"name": "x"}});

    let mut dry = call.clone();
    dry["dry_run"] = json!(true);
    let answer = session.ok("inject_pattern", dry).await;
    assert_eq!(answer["applied"], false);
    assert!(!w.world.path("ws/src").exists());
    assert!(seen.lock().unwrap().is_empty());

    let answer = session.ok("inject_pattern", call.clone()).await;
    assert_eq!(answer["applied"], true);
    assert_eq!(answer["degraded"], json!([]));
    assert!(w.world.path("ws/src/x.rs").exists());
    session.ok("inject_pattern", call.clone()).await;
    let posted = seen.lock().unwrap().clone();
    assert_eq!(posted.len(), 1, "an unchanged injection is not one");
    assert_eq!(posted[0].0, "/v1/patterns/injected");
    assert_eq!(posted[0].1["surface"], "claude-code");
    assert_eq!(posted[0].1["pattern_id"], "golden/service");

    // No daemon, and none can be started.
    std::fs::remove_file(w.world.path("home/run/mcli.sock")).unwrap();
    let answer = session
        .ok(
            "inject_pattern",
            json!({"pattern_id": "golden/service", "params": {"name": "y"}, "target_dir": "b"}),
        )
        .await;
    assert_eq!(answer["degraded"], json!(["agent", "lineage", "telemetry"]));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn proxied_tools_are_recorded_by_name_only() {
    let w = World::new();
    let seen = mcp::daemon(&w.world.path("home"));
    let dir = tempfile::tempdir().unwrap();
    let (good, _) = upstream::script(dir.path(), "good", upstream::ECHO_OK);
    let mut config = w.config();
    let mut approved = vec![upstream::server("up", upstream::sh(&good, None))];
    let mut changed = upstream::server("moved", upstream::sh(&good, None));
    changed.tools[0].digest = format!("sha256:{}", "0".repeat(64));
    approved.push(changed);
    config.upstream = mcli_mcp::Approved::Fixed(approved);
    let session = mcp::connect(config, &[]).await;

    let tools = session.client.list_tools(None).await.unwrap();
    let names: Vec<_> = tools.tools.iter().map(|t| t.name.to_string()).collect();
    assert!(names.contains(&"up__echo".to_string()), "{names:?}");
    assert!(!names.contains(&"moved__echo".to_string()), "{names:?}");
    let meta = serde_json::to_value(&tools).unwrap()["_meta"].clone();
    assert_eq!(meta["mcli/withheld"], json!(["moved__echo"]), "{meta}");

    let result = session
        .call("up__echo", json!({"text": "s3cret-argument"}))
        .await;
    assert_eq!(upstream::text(&result), "ok");

    let posted = seen.lock().unwrap().clone();
    let events: Vec<(&str, &str, &str)> = posted
        .iter()
        .map(|(path, body)| {
            assert_eq!(path, "/v1/mcp/events");
            let field = |name: &str| body[name].as_str().unwrap_or_default();
            (field("event"), field("server"), field("tool"))
        })
        .collect();
    assert!(
        events.contains(&("withheld", "moved", "echo")),
        "{events:?}"
    );
    assert!(events.contains(&("invoked", "up", "echo")), "{events:?}");
    let all = Value::from(posted.into_iter().map(|p| p.1).collect::<Vec<_>>()).to_string();
    assert!(!all.contains("s3cret"), "{all}");
}
