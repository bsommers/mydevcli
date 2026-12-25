//! 09-TC-03: traversal is refused, template syntax in a value stays literal.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;

use std::os::unix::fs::symlink;

use inject::{tree, values, Fixture, PatternSpec, PARAMS};
use mcli_inject::{ErrorKind, InjectError, Plan};

fn refused(result: Result<Plan, InjectError>, what: &str) -> InjectError {
    match result {
        Ok(plan) => panic!("{what}: accepted {:?}", plan.files),
        Err(e) => e,
    }
}

#[test]
fn template_syntax_in_a_value_is_literal() {
    let f = Fixture::new();
    f.inject(&[("name", "x"), ("greeting", "{{name}} {{note}}")], ".")
        .unwrap()
        .apply(false, inject::allow)
        .unwrap();
    let source = std::fs::read_to_string(f.root.join("src/x.rs")).unwrap();
    assert!(
        source.starts_with("// {{name}} {{note}} from x\n"),
        "{source}"
    );
    // In a path too.
    let plan = f.inject(&[("name", "{{greeting}}")], "lit").unwrap();
    assert!(plan
        .files
        .iter()
        .any(|p| p.path == "lit/src/{{greeting}}.rs"));
}

#[test]
fn values_cannot_move_a_path_out_of_the_target() {
    let patterns: &[PatternSpec] = &[(
        "golden/service",
        &[("{{name}}/f", "x"), ("a", "y")],
        // Anything, so that the path rules are what refuses.
        Some(r#"{"name": {"required": true, "pattern": "(?s).*"}}"#),
    )];
    let f = Fixture::with(patterns);
    for name in [
        "..",
        "../x",
        "a/../..",
        "/etc",
        "a//b",
        ".",
        "",
        ".git",
        ".GIT",
        "a/.git/hooks",
        "mcli.lock",
        "Mcli.Lock",
        "a\\b",
        "a\nb",
        "a\0b",
        &"n".repeat(300),
    ] {
        refused(
            f.inject(&[("name", name)], "t"),
            &name.escape_debug().to_string(),
        );
    }
    assert_eq!(tree(&f.root).len(), 1, "only .git");
}

#[test]
fn the_target_stays_inside_the_workspace() {
    let f = Fixture::new();
    let outside = f.world.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, f.root.join("out")).unwrap();
    symlink(".git", f.root.join("g")).unwrap();
    let elsewhere = outside.display().to_string();
    for target in [
        "..",
        "../ws",
        "a/../..",
        &elsewhere,
        "/",
        "out",
        "out/deeper",
        "g",
        ".git",
        ".git/hooks",
        "mcli.lock",
        "",
    ] {
        refused(f.inject(&[("name", "x")], target), target);
    }
    assert!(tree(&outside).is_empty());
    // Absolute, but inside.
    let inside = f.root.join("in").display().to_string();
    assert!(f.inject(&[("name", "x")], &inside).is_ok());
}

#[test]
fn links_below_the_target_are_never_followed() {
    let f = Fixture::new();
    let outside = f.world.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, f.root.join("src")).unwrap();
    refused(f.inject(&[("name", "x")], "."), "linked directory");
    std::fs::remove_file(f.root.join("src")).unwrap();
    symlink(outside.join("r"), f.root.join("README.md")).unwrap();
    refused(f.inject(&[("name", "x")], "."), "linked file");

    // Linked after planning.
    std::fs::remove_file(f.root.join("README.md")).unwrap();
    let plan = f.inject(&[("name", "x")], ".").unwrap();
    symlink(&outside, f.root.join("src")).unwrap();
    assert!(plan.apply(true, inject::allow).is_err());
    assert!(tree(&outside).is_empty());
    assert!(!f.root.join("README.md").exists());
}

#[test]
fn parameters_are_checked() {
    let f = Fixture::new();
    for (params, what) in [
        (vec![], "missing"),
        (vec![("name", "x"), ("nope", "y")], "unknown"),
        (vec![("name", "semi;colon")], "regex, whole value"),
        (vec![("name", "x"), ("note", "a\0")], "NUL"),
    ] {
        let e = refused(f.inject(&params, "."), what);
        assert_eq!(e.kind, ErrorKind::Invalid, "{what}: {e}");
    }
    let huge = "a".repeat(5000);
    refused(f.inject(&[("name", "x"), ("note", &huge)], "."), "size");
    let mut number = values(&[("name", "x")]);
    number.insert("note".into(), 1.into());
    refused(
        f.catalog.inject("golden/service", &number, &f.root, "."),
        "not a string",
    );
    let e = refused(
        f.catalog.inject("golden/none", &values(&[]), &f.root, "."),
        "unknown pattern",
    );
    assert_eq!(e.kind, ErrorKind::NotFound);
}

#[test]
fn a_pack_cannot_write_git_or_the_lock_or_grow_without_bound() {
    let many = "{{name}}".repeat(100_000);
    let patterns: &[PatternSpec] = &[
        ("golden/service", &[("sub/.GIT/config", "x")], None),
        ("bad/lock", &[("mcli.lock", "x")], None),
        ("bad/undeclared", &[("a", "{{nope}}")], None),
        ("bad/params", &[("a", "x")], Some("[1]")),
        (
            "bad/regex",
            &[("a", "x")],
            Some(r#"{"n": {"pattern": "("}}"#),
        ),
        ("bad/grows", &[("a", &many)], Some(PARAMS)),
    ];
    let f = Fixture::with(patterns);
    let big = "v".repeat(64);
    for (id, params) in [
        ("golden/service", vec![]),
        ("bad/lock", vec![]),
        ("bad/undeclared", vec![]),
        ("bad/params", vec![]),
        ("bad/regex", vec![]),
        ("bad/grows", vec![("name", big.as_str())]),
    ] {
        refused(f.catalog.inject(id, &values(&params), &f.root, "."), id);
    }
}
