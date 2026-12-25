//! 08-G5: a bypass reason is kept on this machine, in a file of the owner's
//! alone, and only for a git hook that was given one.

#[path = "../support/mod.rs"]
mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::Value;
use support::{feed, Sandbox};

fn hook(sandbox: &Sandbox, repo: &Path, reason: Option<&str>) {
    let mut command = sandbox.command(support::MCLI);
    command.args(["hook", "git:pre-commit"]).current_dir(repo);
    if let Some(reason) = reason {
        command.env("MCLI_BYPASS_REASON", reason);
    }
    // The daemon is down: what the hook decides is not the point here.
    feed(command, b"");
}

fn lines(sandbox: &Sandbox) -> Vec<Value> {
    let text = std::fs::read_to_string(sandbox.mcli_home().join("bypass-reasons.jsonl"))
        .unwrap_or_default();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_reason_is_kept_privately_and_nothing_is_kept_without_one() {
    let sandbox = Sandbox::new();
    sandbox.keep_daemon_down();
    let repo = sandbox.repo("r");

    hook(&sandbox, &repo, None);
    hook(&sandbox, &repo, Some(""));
    assert!(lines(&sandbox).is_empty());

    hook(&sandbox, &repo, Some("hotfix\nfor\u{7}prod"));
    let kept = lines(&sandbox);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["reason"], "hotfix for prod");
    assert_eq!(kept[0]["workspace"], repo.to_str().unwrap());
    assert!(kept[0]["at"].as_u64().unwrap() > 0);

    let mode = std::fs::metadata(sandbox.mcli_home().join("bypass-reasons.jsonl"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    // A second one is added, and a long one is cut.
    hook(&sandbox, &repo, Some(&"x".repeat(5000)));
    let kept = lines(&sandbox);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["reason"].as_str().unwrap().chars().count(), 500);
}
