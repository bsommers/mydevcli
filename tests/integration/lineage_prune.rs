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

    let feed = Feed::start(&home, DEFAULT_RETENTION_DAYS);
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

#[test]
fn a_retention_of_zero_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&At(dir.path().join("m"))).unwrap();
    home.ensure().unwrap();
    let ancient = file("ancient");
    {
        let mut store = ProvStore::open(&store_path(&home)).unwrap();
        let past = SystemTime::now() - DAY * 1000;
        store
            .insert(&support::action("a", &file("a0"), &ancient), &stored(past))
            .unwrap();
    }
    let feed = Feed::start(&home, 0);
    // A record that is stored shows the writer has run, and has had its
    // first look for old ones.
    feed.graph(support::action("n", &file("n0"), &file("new")));
    feed.drain();
    let until = Instant::now() + Duration::from_secs(10);
    while !stored_node(&home, &file("new")) {
        assert!(Instant::now() < until, "the writer never stored a record");
        std::thread::sleep(Duration::from_millis(50));
    }
    let store = ProvStore::open(&store_path(&home)).unwrap();
    assert!(store.last_prune().unwrap().is_none());
    assert!(stored_node(&home, &ancient));
}

/// Whether the store holds an entity, by what a trace of it finds.
fn stored_node(home: &McliHome, iri: &str) -> bool {
    let store = ProvStore::open(&store_path(home)).unwrap();
    mcli_lineage::trace(&store, &mcli_lineage::Ref::Entity(iri.into())).is_ok_and(|g| g.found)
}
