//! 13: the daemon's lineage writer drops records past the retention, and the
//! store says so.

#[path = "../support/lineage.rs"]
mod support;

use std::time::{Duration, Instant, SystemTime};

use mcli_agent::lineage::{store_path, Feed, DEFAULT_RETENTION_DAYS};
use mcli_core::McliHome;
use mcli_lineage::{Local, ProvStore};
use support::{entity, file};

struct At(std::path::PathBuf);

impl mcli_core::Env for At {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

const DAY: Duration = Duration::from_secs(86_400);

fn stored(at: SystemTime) -> Local {
    Local {
        paths: Vec::new(),
        commit: None,
        recorded_at: at,
    }
}

#[test]
fn records_older_than_the_retention_are_pruned_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&At(dir.path().join("m"))).unwrap();
    home.ensure().unwrap();
    let now = SystemTime::now();
    let old = file("old");
    let recent = file("recent");
    {
        let mut store = ProvStore::open(&store_path(&home)).unwrap();
        let past = now - DAY * (DEFAULT_RETENTION_DAYS + 30);
        store.insert(&[entity(&old)], &stored(past)).unwrap();
        store
            .insert(&[entity(&recent)], &stored(now - DAY))
            .unwrap();
        assert!(store.last_prune().unwrap().is_none());
    }

    let feed = Feed::start(&home);
    let store = ProvStore::open(&store_path(&home)).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    let report = loop {
        if let Some(report) = store.last_prune().unwrap() {
            break report;
        }
        assert!(Instant::now() < until, "nothing was pruned");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(report.nodes, 1);
    assert!(report.older_than < now - DAY * (DEFAULT_RETENTION_DAYS - 1));
    drop(feed);
}
