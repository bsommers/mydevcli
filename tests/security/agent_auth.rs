//! 03-TC-03 (peer check) and 03-TC-04 (path confinement).

use std::io;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use mcli_agent::auth::{allowed, PeerCredentials, SystemPeer};
use mcli_agent::paths::{confine, PathRefused};
use mcli_contracts::HookEvalRequest;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::UnixStream;

struct FakePeer(Option<u32>);

impl PeerCredentials for FakePeer {
    fn uid(&self, _stream: &UnixStream) -> io::Result<u32> {
        self.0.ok_or_else(|| io::Error::other("no credentials"))
    }
}

fn me() -> u32 {
    rustix::process::geteuid().as_raw()
}

#[tokio::test]
async fn tc03_only_our_uid_is_allowed() {
    let (a, _b) = UnixStream::pair().unwrap();
    assert!(allowed(FakePeer(Some(1000)).uid(&a), 1000));
    assert!(!allowed(FakePeer(Some(1001)).uid(&a), 1000));
    assert!(!allowed(FakePeer(Some(0)).uid(&a), 1000));
    assert!(!allowed(FakePeer(None).uid(&a), 1000));
    assert!(!allowed(FakePeer(None).uid(&a), 0));
}

#[tokio::test]
async fn tc03_system_peer_reports_the_kernel_uid() {
    let (a, b) = UnixStream::pair().unwrap();
    for s in [&a, &b] {
        assert_eq!(SystemPeer.uid(s).unwrap(), me());
        assert!(allowed(SystemPeer.uid(s), me()));
        assert!(!allowed(SystemPeer.uid(s), me().wrapping_add(1)));
    }
}

/// `<tmp>/ws` is the workspace; `<tmp>/ws-evil` and `<tmp>/elsewhere` are not.
struct Ws {
    tmp: TempDir,
    root: PathBuf,
}

fn ws() -> Ws {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("ws");
    for d in ["ws/src", "ws-evil", "elsewhere"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    std::fs::write(root.join("src/a.rs"), "a").unwrap();
    std::fs::write(base.join("elsewhere/secret"), "TOPSECRET").unwrap();
    Ws { tmp, root }
}

impl Ws {
    fn base(&self) -> PathBuf {
        self.tmp.path().canonicalize().unwrap()
    }

    fn link(&self, target: impl AsRef<std::path::Path>, at: &str) {
        symlink(target, self.root.join(at)).unwrap();
    }
}

fn request(root: &str, payload: Value) -> HookEvalRequest {
    serde_json::from_value(json!({
        "api_version": "v1",
        "request_id": "r1",
        "trace_id": "0".repeat(32),
        "trigger": "PreToolUse",
        "workspace_root": root,
        "actor": {"surface": "test", "surface_version": "1", "session_id": null},
        "payload": payload,
    }))
    .unwrap()
}

fn write(ws: &Ws, path: &str) -> Result<(), PathRefused> {
    confine(&request(
        ws.root.to_str().unwrap(),
        json!({"kind": "file_write", "path": path, "content": "CONTENTMARK"}),
    ))
}

fn staged(ws: &Ws, entries: &[(&str, &str)]) -> Result<(), PathRefused> {
    let staged: Vec<Value> = entries
        .iter()
        .map(|(path, status)| json!({"path": path, "status": status, "blob_sha": "a".repeat(40)}))
        .collect();
    confine(&request(
        ws.root.to_str().unwrap(),
        json!({"kind": "git", "staged": staged}),
    ))
}

fn assert_refused(ws: &Ws, path: &str) {
    let PathRefused(msg) = write(ws, path).expect_err(path);
    for leak in ["CONTENTMARK", "TOPSECRET", "elsewhere", "ws-evil"] {
        assert!(!msg.contains(leak), "{path:?} leaked {leak}: {msg}");
    }
    assert!(staged(ws, &[(path, "M")]).is_err(), "staged {path:?}");
}

fn assert_accepted(ws: &Ws, path: &str) {
    assert_eq!(write(ws, path), Ok(()), "{path:?}");
    assert_eq!(staged(ws, &[(path, "M")]), Ok(()), "staged {path:?}");
}

#[test]
fn tc04_ordinary_and_new_files_are_accepted() {
    let ws = ws();
    for p in [
        "src/a.rs",
        "./src/a.rs",
        "src/new.rs",
        "new/deep/tree/file",
        "..hidden",
        "a..b/c",
    ] {
        assert_accepted(&ws, p);
    }
}

#[test]
fn tc04_lexical_escapes_are_refused() {
    let ws = ws();
    let abs_inside = ws.root.join("src/a.rs");
    for p in [
        "",
        ".",
        "./",
        "..",
        "../elsewhere/secret",
        "../ws-evil/x",
        "../ws/src/a.rs",
        "src/../src/a.rs",
        "src/../../elsewhere/secret",
        "new/../../x",
        "/etc/passwd",
        abs_inside.to_str().unwrap(),
        "src/a.rs\0",
        "\0",
    ] {
        assert_refused(&ws, p);
    }
    assert_refused(&ws, &"a/".repeat(5000));
}

#[test]
fn tc04_symlinks_leading_outside_are_refused() {
    let ws = ws();
    let base = ws.base();
    ws.link(base.join("elsewhere/secret"), "final_abs");
    ws.link("../elsewhere/secret", "final_rel");
    ws.link(base.join("elsewhere"), "dir");
    ws.link(base.join("ws-evil"), "prefix");
    ws.link("../ws-evil/new", "prefix_dangling");
    ws.link(base.join("elsewhere/nothing"), "dangling");
    ws.link("../nowhere/deeper", "dangling_rel");
    ws.link("dangling", "chain");
    ws.link("..", "parent");
    ws.link("/", "slash");
    ws.link("missing/../../elsewhere/secret", "via_missing");
    ws.link("src/a.rs/../../../elsewhere", "via_file");
    for p in [
        "final_abs",
        "final_rel",
        "dir",
        "dir/secret",
        "dir/new_file",
        "prefix",
        "prefix/x",
        "prefix_dangling",
        "dangling",
        "dangling/child",
        "dangling_rel",
        "chain",
        "parent",
        "parent/elsewhere/secret",
        "slash/etc/passwd",
        "via_missing",
        "via_file",
    ] {
        assert_refused(&ws, p);
    }
}

#[test]
fn tc04_symlink_loops_are_refused() {
    let ws = ws();
    ws.link("self", "self");
    ws.link("pong", "ping");
    ws.link("ping", "pong");
    for p in ["self", "self/x", "ping", "ping/x"] {
        assert_refused(&ws, p);
    }
}

#[test]
fn tc04_symlinks_staying_inside_are_accepted() {
    let ws = ws();
    ws.link("src", "alias");
    ws.link(ws.root.join("src/a.rs"), "abs");
    ws.link("src/later", "dangling_inside");
    ws.link("../ws/src", "out_and_back");
    for p in [
        "alias/a.rs",
        "alias/new",
        "abs",
        "dangling_inside",
        "out_and_back/a.rs",
    ] {
        assert_accepted(&ws, p);
    }
}

#[test]
fn tc04_every_staged_path_is_checked_and_deletions_are_fine() {
    let ws = ws();
    assert_eq!(
        staged(
            &ws,
            &[
                ("gone.rs", "D"),
                ("gone/dir/f", "D"),
                ("src/a.rs/was_dir", "D")
            ]
        ),
        Ok(())
    );
    assert_eq!(staged(&ws, &[]), Ok(()));
    let err = staged(&ws, &[("src/a.rs", "M"), ("../elsewhere/secret", "D")]).unwrap_err();
    assert!(err.0.contains("staged[1]"), "{}", err.0);
}

#[test]
fn tc04_workspace_root_must_be_an_absolute_existing_directory() {
    let ws = ws();
    let file = ws.root.join("src/a.rs");
    let missing = ws.root.join("missing");
    for root in [
        "",
        ".",
        "relative/dir",
        "src",
        file.to_str().unwrap(),
        missing.to_str().unwrap(),
        "/tmp\0",
    ] {
        for payload in [
            json!({"kind": "file_write", "path": "a", "content": ""}),
            json!({"kind": "tool_call", "tool_name": "t", "arguments": {}}),
        ] {
            assert!(confine(&request(root, payload)).is_err(), "{root:?}");
        }
    }
}

#[test]
fn tc04_a_symlinked_workspace_root_is_resolved_first() {
    let ws = ws();
    let alias = ws.base().join("alias");
    symlink(&ws.root, &alias).unwrap();
    let req = |path: &str| {
        request(
            alias.to_str().unwrap(),
            json!({"kind": "file_write", "path": path, "content": ""}),
        )
    };
    assert_eq!(confine(&req("src/a.rs")), Ok(()));
    assert!(confine(&req("../elsewhere/secret")).is_err());
}

#[test]
fn tool_call_arguments_are_not_treated_as_paths() {
    let ws = ws();
    let req = request(
        ws.root.to_str().unwrap(),
        json!({"kind": "tool_call", "tool_name": "Bash",
               "arguments": {"path": "/etc/passwd", "command": "cat ../x"}}),
    );
    assert_eq!(confine(&req), Ok(()));
}
