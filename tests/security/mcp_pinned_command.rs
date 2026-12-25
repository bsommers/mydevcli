//! The bytes a pinned stdio command runs are the bytes that were hashed, even
//! if the file changes between the check and the start.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use mcli_mcp::upstream::{file_digest, pinned_command};
use tokio::process::Command;

fn executable(dir: &Path, name: &str, body: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn pinned(path: &Path) -> Command {
    pinned_command(path, &file_digest(path).unwrap()).unwrap()
}

async fn stdout(mut command: Command) -> String {
    let out = command.stdin(Stdio::null()).output().await.unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[tokio::test]
async fn a_script_replaced_after_the_check_is_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = executable(dir.path(), "server", b"#!/bin/sh\necho approved\n");
    let command = pinned(&path);
    let other = executable(dir.path(), "other", b"#!/bin/sh\necho swapped\n");
    std::fs::rename(other, &path).unwrap();
    assert_eq!(stdout(command).await, "approved\n");
}

#[tokio::test]
async fn a_script_rewritten_in_place_after_the_check_is_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = executable(dir.path(), "server", b"#!/bin/sh\necho approved\n");
    let command = pinned(&path);
    std::fs::write(&path, b"#!/bin/sh\necho swapped\n").unwrap();
    assert_eq!(stdout(command).await, "approved\n");
}

/// A native binary also keeps its path as `argv[0]`, and gets no extra
/// descriptor.
#[tokio::test]
async fn a_binary_rewritten_after_the_check_is_not_run() {
    let dir = tempfile::tempdir().unwrap();
    let shell = std::fs::read("/bin/sh").unwrap();
    let path = executable(dir.path(), "server", &shell);
    let mut command = pinned(&path);
    command.args(["-c", r#"echo "$0"; ls -l /proc/self/fd"#]);
    std::fs::write(&path, b"#!/bin/sh\necho swapped\n").unwrap();
    let out = stdout(command).await;
    assert_eq!(out.lines().next(), path.to_str());
    assert!(!out.contains("memfd"), "{out}");
}

#[test]
fn a_file_that_is_not_executable_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server");
    std::fs::write(&path, b"#!/bin/sh\n").unwrap();
    assert!(pinned_command(&path, &file_digest(&path).unwrap()).is_err());
}
