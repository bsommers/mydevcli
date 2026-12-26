//! Sync, reload and restart under load (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

#[path = "../support/agent_org.rs"]
mod daemon;

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use daemon::*;
use mcli_contracts::OrgState;

fn mode_of(sequence: u64) -> &'static str {
    match sequence % 2 {
        0 => "warn",
        _ => "enforce",
    }
}

// 08-TC-18
#[test]
fn readers_never_see_a_mixed_revision() {
    let org = Org::new();
    org.release("1.0.1", &document(1, mode_of(1)));
    let mut daemon = Daemon::start(&org);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let settings = daemon.settings.clone();
                let done = &done;
                scope.spawn(move || {
                    let mut reads = 0u64;
                    while !done.load(Ordering::Relaxed) || reads == 0 {
                        // Rules and the bundle they came from, taken together.
                        let effective = settings.effective(None);
                        let sequence = effective["org"]["bundle"]["sequence"].as_u64().unwrap();
                        assert_eq!(effective["rules"]["r/one"]["mode"], mode_of(sequence));
                        let answer = settings.org_mcp(std::time::SystemTime::now());
                        assert_eq!(answer.state, OrgState::Ok);
                        assert_eq!(answer.servers.len(), 1);
                        reads += 1;
                    }
                })
            })
            .collect();
        for sequence in 2..30 {
            org.release(
                &format!("1.0.{sequence}"),
                &document(sequence, mode_of(sequence)),
            );
            daemon.reload(&org);
        }
        done.store(true, Ordering::Relaxed);
        for reader in readers {
            reader.join().unwrap();
        }
    });

    let before = daemon.settings.effective(None);
    let restarted = Daemon::start(&org).settings.effective(None);
    assert_eq!(before["revision"], restarted["revision"]);
    assert_eq!(before["org"], restarted["org"]);
    assert_eq!(before["rules"], restarted["rules"]);
}
