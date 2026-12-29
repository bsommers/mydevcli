//! Plan 24, 24-TC-13: `report` carries a keyed repo id and counts, never a
//! path or an identity, in either of its outputs.

#[path = "../support/lineage.rs"]
mod lineage;
#[path = "../support/mod.rs"]
mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::SystemTime;

use mcli_lineage::{Local, ProvStore};
use support::{text, write, Sandbox};

// 24-TC-13
#[test]
fn report_holds_no_path_and_no_identity() {
    let sandbox = Sandbox::new();
    let repo = sandbox.path("CANARYDIR/CANARYREPO");
    std::fs::create_dir_all(&repo).unwrap();
    sandbox.git_ok(&repo, &["init", "-q", "-b", "main"]);
    sandbox.git_ok(
        &repo,
        &["config", "user.email", "canary.person@example.invalid"],
    );
    sandbox.git_ok(&repo, &["config", "user.name", "Canary Person"]);

    // A key, so a repo id can be made; and a lineage store that holds a path and a commit.
    let keys = sandbox.mcli_home().join("telemetry");
    std::fs::create_dir_all(&keys).unwrap();
    write(&keys.join("key"), &"k".repeat(32));
    std::fs::set_permissions(keys.join("key"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let db = sandbox.mcli_home().join("lineage/lineage.db");
    let mut store = ProvStore::open(&db).unwrap();
    let local = Local {
        paths: vec![(lineage::file("v2"), "/home/CANARYHOME/CANARYFILE.py".into())],
        commit: Some((lineage::file("v2"), "c0ffee1".into())),
        recorded_at: SystemTime::now(),
    };
    store
        .insert(
            &lineage::action("a1", &lineage::file("v1"), &lineage::file("v2")),
            &local,
        )
        .unwrap();
    drop(store);

    for kind in ["summary", "findings", "provenance", "architecture"] {
        for json in [true, false] {
            let mut args = vec!["report", "--kind", kind];
            if json {
                args.push("--json");
            }
            let out = sandbox.mcli(&repo, &args, b"");
            assert_eq!(out.status.code(), Some(0), "{kind}: {}", text(&out));
            let all = text(&out);
            for leak in [
                "CANARY",
                "canary.person",
                "Canary Person",
                "c0ffee1",
                sandbox.home().to_str().unwrap(),
                sandbox.mcli_home().to_str().unwrap(),
            ] {
                assert!(!all.contains(leak), "{kind} json={json}: {leak} in {all}");
            }
        }
    }

    // It does say what it counted, and names the repository only by a keyed hash.
    let out = sandbox.mcli(&repo, &["report", "--json"], b"");
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let said = result["actions"].to_string();
    assert!(said.contains(r#""action":"repo""#), "{said}");
    assert!(said.contains("sec/no-eval: 1 activities"), "{said}");
    assert!(said.contains(r#""action":"activities""#), "{said}");
}
