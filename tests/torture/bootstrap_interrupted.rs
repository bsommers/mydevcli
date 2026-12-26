//! Plan 04, TC-05: bootstrap stopped part way.

#[path = "../support/mod.rs"]
mod support;

use std::time::Duration;

use support::{chmod, snapshot, text, write, Sandbox, MCLI};

const CLAUDE_JSON: &str = "{\n  \"token\": \"sk-do-not-copy-me\"\n}\n";

fn account() -> Sandbox {
    let sandbox = Sandbox::new();
    write(
        &sandbox.home().join(".claude/settings.json"),
        "{\"a\": 1}\n",
    );
    write(&sandbox.home().join(".gitconfig"), "[user]\n\tname = me\n");
    write(&sandbox.home().join(".claude.json"), CLAUDE_JSON);
    sandbox
}

fn run(sandbox: &Sandbox, verb: &str) -> std::process::Output {
    sandbox.mcli(&sandbox.home(), &[verb], b"")
}

#[test]
fn a_failure_half_way_can_be_completed_or_undone() {
    for complete in [true, false] {
        let sandbox = account();
        let before = snapshot(&sandbox.home());
        let claude = sandbox.home().join(".claude");
        chmod(&claude, 0o500);
        let out = run(&sandbox, "bootstrap");
        chmod(&claude, 0o755);
        if out.status.success() {
            return; // Running as root: permissions do not bite.
        }
        assert!(text(&out).contains("settings.json"), "{}", text(&out));
        if complete {
            let out = run(&sandbox, "bootstrap");
            assert!(out.status.success(), "{}", text(&out));
        }
        let out = run(&sandbox, "uninstall");
        assert!(out.status.success(), "{}", text(&out));
        let after = snapshot(&sandbox.home());
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            before.keys().collect::<Vec<_>>()
        );
        for (path, (bytes, _)) in &before {
            assert_eq!(&after[path].0, bytes, "{path:?}");
        }
    }
}

#[test]
fn a_kill_at_any_moment_can_be_completed_and_undone() {
    let clean = account();
    let installed = {
        assert!(run(&clean, "bootstrap").status.success());
        std::fs::read_to_string(clean.home().join(".claude/settings.json"))
            .unwrap()
            .replace(clean.mcli_home().to_str().unwrap(), "M")
    };
    for step in 0..60 {
        let sandbox = account();
        let before = snapshot(&sandbox.home());
        let mut child = sandbox
            .command(MCLI)
            .arg("bootstrap")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_micros(400 * step));
        let _ = child.kill();
        child.wait().unwrap();
        // git may still be writing its temporary copy.
        std::thread::sleep(Duration::from_millis(5));

        let out = run(&sandbox, "bootstrap");
        assert!(out.status.success(), "step {step}: {}", text(&out));
        let settings = std::fs::read_to_string(sandbox.home().join(".claude/settings.json"))
            .unwrap()
            .replace(sandbox.mcli_home().to_str().unwrap(), "M");
        assert_eq!(settings, installed, "step {step}");
        let copied = snapshot(&sandbox.mcli_home())
            .values()
            .any(|(bytes, _)| String::from_utf8_lossy(bytes).contains("sk-do-not-copy-me"));
        assert!(!copied, "step {step}");
        let out = run(&sandbox, "uninstall");
        assert!(out.status.success(), "step {step}: {}", text(&out));
        assert_eq!(snapshot(&sandbox.home()), before, "step {step}");
    }
}
