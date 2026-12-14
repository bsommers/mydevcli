//! Plan 03: the real binary starts, serves, reports and stops the daemon.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output};

fn mcli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mcli"))
        .args(args)
        .env("MCLI_HOME", home)
        .output()
        .expect("run mcli")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Stops the daemon even when an assertion fails.
struct Home(tempfile::TempDir);

impl Drop for Home {
    fn drop(&mut self) {
        mcli(self.0.path(), &["agent", "stop"]);
    }
}

#[test]
fn start_answer_the_golden_request_and_stop() {
    let home = Home(tempfile::tempdir().unwrap());
    let dir = home.0.path().join("h");
    let workspace = home.0.path().join("shop");
    std::fs::create_dir_all(&workspace).unwrap();

    let down = mcli(&dir, &["agent", "status"]);
    assert_eq!(down.status.code(), Some(3), "{}", text(&down));
    assert!(text(&down).contains("mcli agent start"));

    let start = mcli(&dir, &["agent", "start"]);
    assert_eq!(start.status.code(), Some(0), "{}", text(&start));
    let again = mcli(&dir, &["agent", "start"]);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again));
    assert!(text(&again).contains("already running"));

    let status = mcli(&dir, &["agent", "status", "--json"]);
    assert_eq!(status.status.code(), Some(0), "{}", text(&status));
    let report: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(report["running"], true);
    assert!(report["pid"].as_u64().is_some());
    let ids: Vec<_> = report["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["component_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"mcli-agent"), "{ids:?}");

    let mut request: serde_json::Value =
        serde_json::from_str(include_str!("../../contracts/fixtures/golden/request.json")).unwrap();
    request["workspace_root"] = workspace.to_str().unwrap().into();
    let body = request.to_string();
    let mut socket = UnixStream::connect(dir.join("run/mcli.sock")).unwrap();
    write!(
        socket,
        "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: mcli\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains(r#""decision":"allow""#), "{reply}");

    let stop = mcli(&dir, &["agent", "stop"]);
    assert_eq!(stop.status.code(), Some(0), "{}", text(&stop));
    assert!(!dir.join("run/mcli.sock").exists());
    assert_eq!(mcli(&dir, &["agent", "status"]).status.code(), Some(3));
    let idle = mcli(&dir, &["agent", "stop"]);
    assert_eq!(idle.status.code(), Some(0), "{}", text(&idle));
}
