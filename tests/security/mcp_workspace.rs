//! An assistant cannot choose where the server writes: only inside the
//! repository it was started in, or one the client declares; and never over a
//! file that differs.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/mcp/client.rs"]
mod mcp;
#[path = "../support/packs.rs"]
mod packs;

use inject::{install, tree, GOLDEN, PARAMS};
use serde_json::{json, Value};

fn world() -> packs::World {
    let world = packs::World::new();
    install(
        &world,
        &world.path("home"),
        &[("golden/service", GOLDEN, Some(PARAMS))],
    );
    for repo in ["ws", "client", "other"] {
        std::fs::create_dir_all(world.path(repo).join(".git")).unwrap();
    }
    world
}

fn call(target: &str) -> Value {
    json!({"pattern_id": "golden/service", "params": {"name": "x"}, "target_dir": target})
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_stay_in_the_workspace_or_a_client_root() {
    let world = world();
    let ws = world.path("ws").canonicalize().unwrap();
    let client = world.path("client").canonicalize().unwrap();
    let other = world.path("other").canonicalize().unwrap();
    std::os::unix::fs::symlink(&other, ws.join("link")).unwrap();
    let session = mcp::connect(mcp::config(&world.path("home"), &ws), &[&client]).await;
    let before = tree(&other);
    for target in [
        other.to_str().unwrap(),
        "..",
        "../other",
        "link",
        "/",
        ".git",
    ] {
        session.refused("inject_pattern", call(target)).await;
    }
    assert_eq!(tree(&other), before);
    assert!(!ws.join("src").exists());

    let inside = client.join("api");
    session
        .ok("inject_pattern", call(inside.to_str().unwrap()))
        .await;
    assert!(inside.join("src/x.rs").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn there_is_no_force_and_no_extra_argument() {
    let world = world();
    let ws = world.path("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/x.rs"), "mine\n").unwrap();
    let session = mcp::connect(mcp::config(&world.path("home"), &ws), &[]).await;
    assert!(session
        .refused("inject_pattern", call("."))
        .await
        .contains("differs"));
    let mut forced = call(".");
    forced["force"] = json!(true);
    session.refused("inject_pattern", forced).await;
    assert_eq!(
        std::fs::read_to_string(ws.join("src/x.rs")).unwrap(),
        "mine\n"
    );
    assert!(!ws.join("README.md").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_home_directory_or_no_repository_is_not_a_workspace() {
    let world = world();
    let user = world.path("user");
    std::fs::create_dir_all(user.join(".git")).unwrap();
    std::fs::create_dir_all(user.join("notes")).unwrap();
    let bare = tempfile::tempdir().unwrap();
    for cwd in [user.join("notes"), user.clone(), bare.path().to_path_buf()] {
        let mut config = mcp::config(&world.path("home"), &cwd);
        config.user_home = Some(user.clone());
        let session = mcp::connect(config, &[]).await;
        let message = session.refused("inject_pattern", call(".")).await;
        assert!(message.contains("workspace"), "{message}");
    }
    assert!(!user.join("notes/src").exists() && !user.join("src").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_daemon_the_fail_policy_decides() {
    let world = world();
    let ws = world.path("ws").canonicalize().unwrap();
    std::fs::write(
        world.path("home").join("policy-fallback.json"),
        json!({"api_version": "v1", "classes": {"standard": "fail_closed"}, "workspaces": {}})
            .to_string(),
    )
    .unwrap();
    let session = mcp::connect(mcp::config(&world.path("home"), &ws), &[]).await;
    let message = session.refused("inject_pattern", call(".")).await;
    assert!(message.contains("mcli/fail-policy"), "{message}");
    assert!(!ws.join("src").exists() && !ws.join("mcli.lock").exists());
}
