//! An injected file is judged as an assistant's write of it would be, whoever
//! asks for the injection.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mcp/process.rs"]
mod process;
#[path = "../support/mod.rs"]
mod support;

use inject::{golden_pack, post_to, tree};
use process::{call, connect, Agent};
use serde_json::{json, Value};
use support::{text, Sandbox};

const BAD: &str = "db.query(\"SELECT * FROM {{table}} WHERE id = \" + id);\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_file_refuses_the_whole_injection_for_every_caller() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let world = packs::World::new();
    golden_pack(
        &world,
        &sandbox.mcli_home(),
        &[("template/a.md", "harmless\n"), ("template/query.ts", BAD)],
    );
    let repo = sandbox.repo("shop");
    let before = tree(&repo);

    let cli = |extra: &[&str]| {
        let mut args = vec![
            "pattern",
            "inject",
            "db/find-by-id",
            "--param",
            "table=users",
        ];
        args.extend_from_slice(extra);
        sandbox.mcli(&repo, &args, b"")
    };
    for extra in [&[][..], &["--force"][..]] {
        let out = cli(extra);
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert!(text(&out).contains("sec/no-raw-sql"), "{}", text(&out));
        assert_eq!(tree(&repo), before, "{extra:?}");
    }

    let request = json!({
        "pattern_id": "db/find-by-id",
        "target_dir": repo.to_str().unwrap(),
        "params": {"table": "users"},
    });
    let (status, body) = post_to(&sandbox.mcli_home().join("run/mcli.sock"), &request);
    assert_eq!(status, 403, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("sec/no-raw-sql"),
        "{body}"
    );
    assert_eq!(tree(&repo), before);

    let client = connect(sandbox, &repo, &[]).await;
    let answer: Value = call(
        &client,
        "inject_pattern",
        json!({"pattern_id": "db/find-by-id", "params": {"table": "users"}}),
    )
    .await;
    assert_eq!(answer["isError"], true, "{answer}");
    assert!(answer.to_string().contains("sec/no-raw-sql"), "{answer}");
    assert_eq!(tree(&repo), before);
    client.cancel().await.unwrap();
}
