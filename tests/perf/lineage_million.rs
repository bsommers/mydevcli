//! 13-TC-06: trace under 1 s with a million edges. The budget holds in debug
//! and release builds: a trace reads only what it returns.

#[path = "../support/lineage.rs"]
mod support;

use std::time::{Duration, Instant};

use mcli_lineage::{trace, Ref};
use support::*;

#[test]
fn tc_13_06_trace_at_a_million_edges() {
    let (dir, mut store) = store();
    for i in 0..50 {
        store
            .insert(
                &action(
                    &format!("a{i}"),
                    &file(&format!("v{i}")),
                    &file(&format!("v{}", i + 1)),
                ),
                &local(1),
            )
            .unwrap();
    }
    // Bulk filler straight into the table: other files, all under the same rule.
    let db = rusqlite::Connection::open(dir.path().join("lineage/lineage.db")).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999999)
         INSERT INTO edges (src, pred, dst, plan)
         SELECT 'urn:mcli:activity:noise' || i, 0, ?1, '' FROM n",
        [RULE],
    )
    .unwrap();
    let edges: i64 = db
        .query_row("SELECT count(*) FROM edges", [], |r| r.get(0))
        .unwrap();
    assert!(edges > 1_000_000);

    let start = Instant::now();
    let graph = trace(&store, &Ref::Entity(file("v50"))).unwrap();
    let took = start.elapsed();
    assert!(graph.found && graph.nodes.len() > 100);
    assert!(took < Duration::from_secs(1), "{took:?}");
}
