//! Drives the built `mcli` binary.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Output};

fn mcli(args: &[&OsStr], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcli"));
    cmd.args(args)
        .env_remove("MCLI_LOG")
        .env("MCLI_HOME", "/srv/mcli-smoke");
    cmd.envs(env.iter().copied()).output().expect("run mcli")
}

fn args(list: &[&'static str]) -> Vec<&'static OsStr> {
    list.iter().map(|a| OsStr::new(*a)).collect()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn version_flag_prints_name_and_version() {
    let out = mcli(&args(&["--version"]), &[]);
    assert!(out.status.success());
    assert_eq!(
        text(&out.stdout),
        format!("mcli {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn help_lists_the_command_tree() {
    let out = mcli(&args(&["--help"]), &[]);
    assert!(out.status.success());
    assert!(text(&out.stdout).contains("paths"));
}

// 01-TC-07
#[test]
fn usage_errors_exit_2_and_keep_stdout_empty() {
    let bad = OsStr::from_bytes(b"\xff\xfe");
    for case in [
        vec![],
        args(&["nope"]),
        args(&["paths", "--nope"]),
        vec![bad],
    ] {
        let out = mcli(&case, &[]);
        assert_eq!(out.status.code(), Some(2), "{case:?}");
        assert!(out.stdout.is_empty(), "{case:?}");
        assert!(text(&out.stderr).contains("Usage"), "{case:?}");
    }
}

#[test]
fn paths_reports_the_home_layout_as_json() {
    let out = mcli(&args(&["paths", "--json"]), &[]);
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["home"], "/srv/mcli-smoke");
    assert_eq!(json["socket"], "/srv/mcli-smoke/run/mcli.sock");
}

#[test]
fn paths_failure_exits_1_with_a_hint() {
    let out = mcli(&args(&["paths"]), &[("MCLI_HOME", ""), ("HOME", "")]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(text(&out.stderr).contains("hint:"));
}

#[test]
fn logs_go_to_stderr_at_the_requested_level() {
    let quiet = mcli(&args(&["paths", "--json"]), &[]);
    assert!(quiet.stderr.is_empty());

    let loud = mcli(&args(&["paths", "--json"]), &[("MCLI_LOG", "debug")]);
    assert!(text(&loud.stderr).contains("DEBUG"));
    assert_eq!(loud.stdout, quiet.stdout);

    let junk = mcli(&args(&["paths", "--json"]), &[("MCLI_LOG", "=[[")]);
    assert!(junk.status.success());
    assert_eq!(junk.stdout, quiet.stdout);
}

#[test]
fn non_utf8_home_is_honoured_not_ignored() {
    let out = Command::new(env!("CARGO_BIN_EXE_mcli"))
        .arg("paths")
        .env("MCLI_HOME", OsStr::from_bytes(b"/srv/m\xff"))
        .output()
        .expect("run mcli");
    assert!(out.status.success());
    assert!(out.stdout.windows(7).any(|w| w == b"/srv/m\xef"), "{out:?}");
}
