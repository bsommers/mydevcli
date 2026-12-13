//! 02-TC-07

use std::path::{Path, PathBuf};
use std::process::Command;

use mcli_contracts::breaking_changes;
use prost_types::FileDescriptorSet;

const BASE: &str = r#"syntax = "proto3"; package t.v1;
enum E { E_UNSPECIFIED = 0; E_A = 1; }
message M { string a = 1; int32 b = 2; E e = 3; }
service S { rpc Go(M) returns (M); }"#;

fn compile(dir: &Path, files: &[&str]) -> FileDescriptorSet {
    protox::compile(files, [dir]).expect("protos compile")
}

fn one(source: &str) -> FileDescriptorSet {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t.proto"), source).unwrap();
    compile(dir.path(), &["t.proto"])
}

#[test]
fn removals_and_retypes_are_reported() {
    for (from, to, expect) in [
        ("int32 b = 2;", "", "t.v1.M: field 2 (b) removed"),
        (
            "int32 b = 2;",
            "int64 b = 2;",
            "t.v1.M: field 2 (b) retyped",
        ),
        ("int32 b = 2;", "repeated int32 b = 2;", "retyped"),
        ("string a = 1;", "string z = 1;", "renamed"),
        ("E_A = 1;", "", "t.v1.E: value 1 (E_A) removed"),
        ("rpc Go(M) returns (M);", "", "t.v1.S: method Go removed"),
        ("returns (M)", "returns (stream M)", "method Go changed"),
    ] {
        let found = breaking_changes(&one(BASE), &one(&BASE.replace(from, to)));
        assert!(
            found.iter().any(|f| f.contains(expect)),
            "{from:?}: {found:?}"
        );
    }
}

#[test]
fn additions_are_allowed() {
    let grown = BASE.replace("E e = 3;", "E e = 3; string more = 4;") + "message N {}";
    assert_eq!(
        breaking_changes(&one(BASE), &one(&grown)),
        Vec::<String>::new()
    );
}

fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[test]
fn contracts_do_not_break_the_last_tag() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let Some(tag) = git(&root, &["describe", "--tags", "--abbrev=0"]) else {
        eprintln!("no tag yet: nothing to compare against");
        return;
    };
    let tag = String::from_utf8(tag).unwrap().trim().to_owned();
    let listed = git(
        &root,
        &["ls-tree", "-r", "--name-only", &tag, "contracts/proto"],
    )
    .expect("list tagged protos");
    let old = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for path in String::from_utf8(listed).unwrap().lines() {
        let name = path.strip_prefix("contracts/proto/").unwrap();
        let to = old.path().join(name);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, git(&root, &["show", &format!("{tag}:{path}")]).unwrap()).unwrap();
        files.push(name.to_owned());
    }
    if files.is_empty() {
        eprintln!("{tag} has no protos");
        return;
    }
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let now = compile(&root.join("contracts/proto"), &names);
    let found = breaking_changes(&compile(old.path(), &names), &now);
    assert!(found.is_empty(), "breaking since {tag}: {found:#?}");
}
