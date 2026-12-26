#[path = "../support/packs.rs"]
mod support;

use mcli_packs::LoadOptions;
use support::*;

// 07-TC-10
#[test]
fn concurrent_syncs_leave_one_valid_lock() {
    let w = World::new();
    let names = ["org/a", "org/b", "org/c"];
    for name in names {
        let rules = [(name, "enforce", "")];
        let mut p = pack(name, "1.0.0", "security");
        p.rules = &rules;
        w.publish("r", &p);
    }
    let config = w.config(names.iter().map(|n| w.source(n, "r")).collect());
    for _ in 0..10 {
        let _ = std::fs::remove_dir_all(w.path("home"));
        let _ = std::fs::remove_file(w.path("mcli.lock"));
        let reports: Vec<_> = std::thread::scope(|s| {
            (0..8)
                .map(|_| s.spawn(|| w.sync(&config)))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect()
        });
        assert!(reports.iter().all(|r| r.failures.is_empty()));
        assert!(reports.iter().all(|r| r.revision == reports[0].revision));
        let lock = std::fs::read(w.path("mcli.lock")).unwrap();
        let lock: mcli_contracts::Lock =
            mcli_contracts::decode(mcli_contracts::Kind::Lock, &lock).unwrap();
        assert_eq!(lock.packs.len(), 3);
        let active = w
            .store()
            .load(&w.trust(), &LoadOptions::new(now()))
            .unwrap()
            .unwrap();
        assert_eq!(
            Some(active.snapshot().revision),
            reports[0].revision.clone()
        );
    }
}
