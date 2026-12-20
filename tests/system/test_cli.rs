//! Plan 24: `mcli test` through the real binary, with stand-in runners on PATH.

#[path = "../support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::process::Output;

use mcli_contracts::{parse, Kind};
use serde_json::Value;
use support::{feed, script, text, write, Sandbox, MCLI};

/// Runs `mcli` in `repo` with `bin` first on PATH.
fn mcli(sandbox: &Sandbox, repo: &Path, bin: &Path, args: &[&str]) -> Output {
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let mut command = sandbox.command(MCLI);
    command.args(args).current_dir(repo).env("PATH", path);
    feed(command, b"")
}

/// A `cargo` that logs its arguments and exits with the code in `cargo.code`.
fn fake_cargo(sandbox: &Sandbox) -> (PathBuf, PathBuf) {
    let bin = sandbox.path("bin");
    let log = sandbox.path("cargo.log");
    script(
        &bin.join("cargo"),
        &format!(
            "echo \"cargo $*\" >> '{log}'\necho runner-output\nexit $(cat '{code}' 2>/dev/null || echo 0)",
            log = log.display(),
            code = sandbox.path("cargo.code").display(),
        ),
    );
    (bin, log)
}

fn envelope(out: &Output) -> Value {
    parse(Kind::VerbResult, &out.stdout).unwrap_or_else(|e| panic!("{e:?}: {}", text(out)));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn test_runs_the_detected_runner_and_reports_it() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    write(&repo.join("Cargo.toml"), "[package]");
    let (bin, log) = fake_cargo(&sandbox);

    let out = mcli(
        &sandbox,
        &repo,
        &bin,
        &["test", "--json", "--", "-q", "--lib"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["outcome"], "pass");
    assert_eq!(result["actions"][0]["action"], "passed");
    assert_eq!(result["actions"][0]["detail"], "cargo test -q --lib");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "cargo test -q --lib\n"
    );
    // The runner's output went to stderr, and the command was said first.
    assert!(!String::from_utf8_lossy(&out.stdout).contains("runner-output"));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("+ cargo test -q --lib") && err.contains("runner-output"),
        "{err}"
    );
}

#[test]
fn a_failing_run_exits_1_with_the_runners_code_in_the_output() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    write(&repo.join("Cargo.toml"), "[package]");
    let (bin, _) = fake_cargo(&sandbox);
    write(&sandbox.path("cargo.code"), "101");

    let out = mcli(&sandbox, &repo, &bin, &["test", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["outcome"], "blocked");
    assert_eq!(result["actions"][0]["detail"], "cargo test: exit 101");
}

#[test]
fn a_dry_run_names_the_command_and_runs_nothing() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    write(&repo.join("Cargo.toml"), "[package]");
    let (bin, log) = fake_cargo(&sandbox);

    let out = mcli(&sandbox, &repo, &bin, &["test", "--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result = envelope(&out);
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["actions"][0]["action"], "would-run");
    assert!(!log.exists());
}

#[test]
fn no_runner_and_no_repository_are_errors() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    write(&repo.join("README.md"), "x");
    let bin = sandbox.path("bin");
    let out = mcli(&sandbox, &repo, &bin, &["test", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(envelope(&out)["outcome"], "error");

    let outside = sandbox.path("plain");
    std::fs::create_dir_all(&outside).unwrap();
    let out = mcli(&sandbox, &outside, &bin, &["test", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(envelope(&out)["error"]
        .as_str()
        .unwrap()
        .contains("worktree"));
}

#[test]
fn a_package_json_without_a_test_script_is_not_a_runner() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    write(&repo.join("package.json"), r#"{"scripts":{"build":"x"}}"#);
    let bin = sandbox.path("bin");
    let out = mcli(&sandbox, &repo, &bin, &["test", "--dry-run", "--json"]);
    assert_eq!(envelope(&out)["outcome"], "error");
    write(&repo.join("package.json"), r#"{"scripts":{"test":"x"}}"#);
    let out = mcli(&sandbox, &repo, &bin, &["test", "--dry-run", "--json"]);
    assert_eq!(envelope(&out)["actions"][0]["detail"], "npm test");
}
