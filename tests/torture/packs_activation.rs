#[path = "../support/packs.rs"]
mod support;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use mcli_packs::{LoadOptions, SourcesConfig, Store, SyncOptions, Update};
use support::*;

const CHILD: &str = "MCLI_PACKS_CHILD";

fn options(root: &Path) -> SyncOptions {
    let mut o = SyncOptions::new(root.join("mcli.lock"), now());
    o.allow_downgrade = true;
    o.update = Update::All;
    o
}

fn config(root: &Path, which: &str) -> SourcesConfig {
    SourcesConfig::load(&root.join(format!("{which}.yaml"))).unwrap()
}

/// Run only by the test below: flips between two releases until killed.
#[test]
fn child_flips_until_killed() {
    let Ok(root) = std::env::var(CHILD) else {
        return;
    };
    let root = Path::new(&root);
    let store = Store::new(&root.join("home"));
    loop {
        for which in ["v1", "v2"] {
            store.sync(&config(root, which), &options(root)).unwrap();
        }
    }
}

// 07-TC-06
#[test]
fn a_kill_during_activation_leaves_one_whole_snapshot() {
    let w = World::new();
    for (repo, version) in [("v1", "1.0.0"), ("v2", "1.1.0")] {
        let mut yaml = String::from("packs:\n");
        for name in ["org/a", "org/b", "org/c"] {
            let rules = [(name, "enforce", "")];
            let mut p = pack(name, version, "security");
            p.rules = &rules;
            w.publish(repo, &p);
            yaml += &format!("  - {{name: {name}, source: {repo}, constraint: ^1, pin: exact}}\n");
        }
        yaml += &format!(
            "trust:\n  - {{identity: org@test, key: \"{}\"}}\n",
            w.key.public_key()
        );
        write_private(&w.path(&format!("{repo}.yaml")), &yaml);
    }
    let root = w.dir.path();
    let store = w.store();
    let revision = |which| {
        store
            .sync(&config(root, which), &options(root))
            .unwrap()
            .revision
            .unwrap()
    };
    let whole = [revision("v1"), revision("v2")];
    assert_ne!(whole[0], whole[1]);

    let mut seen = [0usize; 2];
    for round in 0..40u64 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["child_flips_until_killed", "--exact"])
            .env(CHILD, root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(5 + (round * 7) % 60));
        assert!(
            child.try_wait().unwrap().is_none(),
            "child stopped by itself"
        );
        child.kill().unwrap();
        child.wait().unwrap();

        let active = store
            .load(&w.trust(), &LoadOptions::new(now()))
            .unwrap()
            .unwrap();
        let got = active.snapshot().revision;
        let at = whole
            .iter()
            .position(|r| *r == got)
            .expect("a mixed snapshot");
        seen[at] += 1;
        let lock = std::fs::read(w.path("mcli.lock")).unwrap();
        mcli_contracts::parse(mcli_contracts::Kind::Lock, &lock).unwrap();
    }
    println!("kills: 40, old: {}, new: {}", seen[0], seen[1]);
}
