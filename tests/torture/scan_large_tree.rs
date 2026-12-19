//! 24-TC-12: `scan` over a large tree with binary and 10 MiB files asks in bounded
//! batches, never sends what the engine would refuse, and names every skip.

#[path = "../support/mod.rs"]
mod support;

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use support::{response, text, write, Sandbox};

const SMALL: usize = 650;

#[test]
fn bounded_batches_and_listed_skips() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    for n in 0..SMALL {
        write(&repo.join(format!("d{}/f{n}.rs", n % 7)), "fn main() {}\n");
    }
    std::fs::write(
        repo.join("blob.bin"),
        (0..4096u32).map(|n| (n % 251) as u8).collect::<Vec<_>>(),
    )
    .unwrap();
    std::fs::write(repo.join("huge.txt"), vec![b'a'; 10 * 1024 * 1024]).unwrap();
    std::fs::write(repo.join("big.rs"), vec![b'b'; 3 * 1024 * 1024]).unwrap();
    sandbox.git_ok(&repo, &["add", "-A"]);

    let seen = sandbox.fake_daemon(Arc::new(|_: &Value| (200, response("allow", json!([])))));
    let out = sandbox.mcli(&repo, &["scan", "--json"], b"");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["verb"], "scan");

    let requests = seen.lock().unwrap();
    let mut sent = BTreeSet::new();
    for request in requests.iter() {
        let staged = request["payload"]["staged"].as_array().unwrap();
        assert!(staged.len() <= 200, "{} files in one request", staged.len());
        sent.extend(
            staged
                .iter()
                .map(|f| f["path"].as_str().unwrap().to_owned()),
        );
    }
    assert!(requests.len() >= 4, "{} requests", requests.len());
    assert!(!sent.contains("huge.txt") && !sent.contains("big.rs"));
    assert!(sent.contains("blob.bin"));
    assert_eq!(sent.len(), SMALL + 1);

    let degraded = result["degraded"].to_string();
    assert!(
        degraded.contains("huge.txt") && degraded.contains("big.rs"),
        "{degraded}"
    );

    // Whatever was skipped fails a strict run.
    let strict = sandbox.mcli(&repo, &["scan", "--strict"], b"");
    assert_eq!(strict.status.code(), Some(1), "{}", text(&strict));
    // And so does naming nothing.
    let none = sandbox.mcli(&repo, &["scan", "nowhere"], b"");
    assert_eq!(none.status.code(), Some(1), "{}", text(&none));
}
