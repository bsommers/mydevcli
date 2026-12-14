//! `mcli pattern inject` and `/v1/patterns/inject` through the real binary and
//! daemon (09-TC-02, 03).

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;
#[path = "../support/mod.rs"]
mod support;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Output;
use std::time::{Duration, Instant};

use inject::{install, tree, GOLDEN, PARAMS};
use serde_json::{json, Value};
use support::{text, Sandbox};

fn ok(out: Output) -> String {
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(out.stdout).unwrap()
}

/// Stops the daemon even when an assertion fails.
struct Agent(Sandbox);

impl Drop for Agent {
    fn drop(&mut self) {
        self.0.mcli(self.0.dir.path(), &["agent", "stop"], b"");
    }
}

fn post(sandbox: &Sandbox, body: &Value) -> (u16, Value) {
    let body = body.to_string();
    let mut socket = UnixStream::connect(sandbox.mcli_home().join("run/mcli.sock")).unwrap();
    write!(
        socket,
        "POST /v1/patterns/inject HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap())
}

/// Recording is off the request path, so wait for it.
fn lineage(sandbox: &Sandbox, repo: &Path, file: &str) -> String {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let out = sandbox.mcli(repo, &["lineage", file, "--json"], b"");
        let answer = String::from_utf8_lossy(&out.stdout).into_owned();
        if answer.contains("urn:mcli:pattern:golden/service") || Instant::now() > until {
            return answer;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_command_injects_records_and_alone_can_force() {
    let agent = Agent(Sandbox::new());
    let sandbox = &agent.0;
    let world = packs::World::new();
    install(
        &world,
        &sandbox.mcli_home(),
        &[("golden/service", GOLDEN, Some(PARAMS))],
    );
    let repo = sandbox.repo("shop");
    let inject = |extra: &[&str]| {
        let mut args = vec!["pattern", "inject", "golden/service", "--param", "name=x"];
        args.extend_from_slice(extra);
        sandbox.mcli(&repo, &args, b"")
    };

    let before = tree(&repo);
    let dry: Value = serde_json::from_str(&ok(inject(&["--dry-run", "--json"]))).unwrap();
    assert_eq!(dry["files"][1]["action"], "create");
    assert_eq!(dry["applied"], false);
    assert_eq!(tree(&repo), before);

    let first: Value = serde_json::from_str(&ok(inject(&["--json"]))).unwrap();
    assert_eq!(first["applied"], true);
    assert_eq!(first["degraded"], json!([]));
    let answer = lineage(sandbox, &repo, "src/x.rs");
    assert!(
        answer.contains("urn:mcli:pattern:golden/service"),
        "{answer}"
    );
    assert!(ok(inject(&[])).contains("unchanged src/x.rs"));

    std::fs::write(repo.join("src/x.rs"), "mine\n").unwrap();
    let refused = inject(&[]);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    assert!(text(&refused).contains("--force"), "{}", text(&refused));

    // The API: absolute target, no force, the same conflict.
    let mut request = json!({
        "pattern_id": "golden/service",
        "target_dir": repo.to_str().unwrap(),
        "params": {"name": "x"},
    });
    let (status, body) = post(sandbox, &request);
    assert_eq!((status, &body["error"]["code"]), (409, &json!("conflict")));
    request["force"] = json!(true);
    assert_eq!(post(sandbox, &request).0, 400);
    assert_eq!(
        std::fs::read_to_string(repo.join("src/x.rs")).unwrap(),
        "mine\n"
    );
    assert!(ok(inject(&["--force"])).contains("overwrite src/x.rs"));

    request.as_object_mut().unwrap().remove("force");
    request["target_dir"] = json!(repo.join("api").to_str().unwrap());
    let (status, body) = post(sandbox, &request);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["files"][0]["path"], "api/README.md");
    assert_eq!(body["degraded"], json!([]));
    let answer = lineage(sandbox, &repo, "api/src/x.rs");
    assert!(
        answer.contains("urn:mcli:pattern:golden/service"),
        "{answer}"
    );

    request["target_dir"] = json!(sandbox.path("nowhere").to_str().unwrap());
    assert_eq!(post(sandbox, &request).0, 400);
    request["target_dir"] = json!("api");
    assert_eq!(post(sandbox, &request).0, 400);
}
