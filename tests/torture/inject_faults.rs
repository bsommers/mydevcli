//! 09-TC-04: local edits are refused and a failure part-way changes nothing.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;

use std::os::unix::fs::PermissionsExt;

use inject::{tree, Fixture};
use mcli_inject::{Action, ErrorKind};

const P: &[(&str, &str)] = &[("name", "x")];

#[test]
fn a_local_edit_is_refused_and_force_overwrites_it() {
    let f = Fixture::new();
    f.inject(P, ".")
        .unwrap()
        .apply(false, inject::allow)
        .unwrap();
    std::fs::write(f.root.join("src/x.rs"), "mine\n").unwrap();
    std::fs::remove_file(f.root.join("README.md")).unwrap();
    let before = tree(&f.root);
    let plan = f.inject(P, ".").unwrap();
    assert_eq!(plan.files[0].action, Action::Create);
    assert_eq!(plan.files[1].action, Action::Conflict);
    assert_eq!(
        plan.apply(false, inject::allow).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(tree(&f.root), before);

    let applied = plan.apply(true, inject::allow).unwrap();
    assert_eq!(applied.written.len(), 2);
    assert!(applied.written[1].from.is_some());
    assert_ne!(
        std::fs::read_to_string(f.root.join("src/x.rs")).unwrap(),
        "mine\n"
    );
}

#[test]
fn an_edit_made_after_planning_is_refused() {
    let f = Fixture::new();
    let plan = f.inject(P, ".").unwrap();
    std::fs::create_dir_all(f.root.join("src")).unwrap();
    std::fs::write(f.root.join("src/x.rs"), "mine\n").unwrap();
    let before = tree(&f.root);
    assert_eq!(
        plan.apply(false, inject::allow).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(tree(&f.root), before);
}

#[test]
fn a_directory_that_cannot_be_written_leaves_nothing_behind() {
    let f = Fixture::new();
    let src = f.root.join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o500)).unwrap();
    let before = tree(&f.root);
    let result = f.inject(P, ".").unwrap().apply(false, inject::allow);
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Root ignores the mode; nothing to prove then.
    if result.is_err() {
        assert_eq!(tree(&f.root), before);
    }
}

#[test]
fn a_failure_while_committing_is_rolled_back() {
    for force in [false, true] {
        let f = Fixture::new();
        if force {
            std::fs::write(f.root.join("README.md"), "mine\n").unwrap();
        }
        let plan = f.inject(P, "d").unwrap();
        let plan_root = if force {
            f.inject(P, ".").unwrap()
        } else {
            plan
        };
        let target = f.root.join(&plan_root.files[1].path);
        let mut expected = tree(&f.root);
        let result = plan_root.apply_observed(force, inject::allow, |path| {
            // Something takes the second destination just before it is written.
            if path.ends_with("x.rs") {
                std::fs::create_dir_all(target.join("taken")).unwrap();
            }
        });
        assert!(result.is_err());
        let mut after = tree(&f.root);
        // What the other writer made stays; nothing of ours does.
        let theirs = target.strip_prefix(&f.root).unwrap().to_path_buf();
        after.retain(|p, _| !p.starts_with(&theirs));
        for dir in theirs.ancestors().skip(1) {
            after.remove(dir);
            expected.remove(dir);
        }
        assert_eq!(after, expected, "force={force}");
    }
}

#[test]
fn an_unreadable_lock_is_refused_before_anything_is_written() {
    let f = Fixture::new();
    for lock in ["not json", "{}"] {
        std::fs::write(f.root.join("mcli.lock"), lock).unwrap();
        let before = tree(&f.root);
        assert!(f
            .inject(P, ".")
            .unwrap()
            .apply(true, inject::allow)
            .is_err());
        assert_eq!(tree(&f.root), before);
    }
    std::fs::remove_file(f.root.join("mcli.lock")).unwrap();
    std::fs::create_dir(f.root.join("mcli.lock")).unwrap();
    let before = tree(&f.root);
    assert!(f
        .inject(P, ".")
        .unwrap()
        .apply(false, inject::allow)
        .is_err());
    assert_eq!(tree(&f.root), before);
}
