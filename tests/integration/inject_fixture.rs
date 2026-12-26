//! The golden pack's pattern loads and injects.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;

use std::time::SystemTime;

use inject::{golden_pack, values};
use mcli_inject::Catalog;

#[test]
fn the_golden_pattern_loads_and_injects() {
    let world = packs::World::new();
    golden_pack(&world, &world.path("home"), &[]);
    let catalog = Catalog::load(&world.path("home"), SystemTime::now()).unwrap();
    assert!(catalog.degraded.is_empty(), "{:?}", catalog.degraded);
    let list = catalog.list();
    assert_eq!(list[0].id, "db/find-by-id");
    assert!(list[0].params["table"].required);

    let root = world.path("ws");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let params = values(&[("table", "users")]);
    let plan = catalog
        .inject("db/find-by-id", &params, &root, ".")
        .unwrap();
    plan.apply(false, inject::allow).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("query.ts")).unwrap(),
        "export const byId = \"SELECT * FROM users WHERE id = $1\";\n"
    );
    let hostile = values(&[("table", "users; DROP TABLE x")]);
    assert!(catalog
        .inject("db/find-by-id", &hostile, &root, ".")
        .is_err());
}
