//! `/v1/patterns/inject` takes no home directory, nothing holding it and not
//! the file system root as a workspace.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mcp/process.rs"]
mod process;
#[path = "../support/mod.rs"]
mod support;

use inject::{install, post_to, GOLDEN, PARAMS};
use process::Agent;
use serde_json::json;
use support::{text, Sandbox};

#[test]
fn the_home_directory_and_what_holds_it_are_refused() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let world = packs::World::new();
    install(
        &world,
        &sandbox.mcli_home(),
        &[("golden/service", GOLDEN, Some(PARAMS))],
    );
    // A home directory, and its parent, under version control.
    std::fs::create_dir_all(sandbox.home().join(".git")).unwrap();
    std::fs::create_dir_all(sandbox.path(".git")).unwrap();
    let started = sandbox.mcli(sandbox.dir.path(), &["agent", "start"], b"");
    assert!(started.status.success(), "{}", text(&started));
    for target in [
        sandbox.home(),
        sandbox.home().join("notes"),
        sandbox.path("elsewhere"),
        "/".into(),
    ] {
        let (status, body) = post_to(
            &sandbox.mcli_home().join("run/mcli.sock"),
            &json!({
                "pattern_id": "golden/service",
                "target_dir": target.to_str().unwrap(),
                "params": {"name": "x"},
            }),
        );
        assert_eq!(status, 400, "{}: {body}", target.display());
    }
    assert!(!sandbox.home().join("src").exists());
    assert!(!sandbox.path("elsewhere").exists());
}
