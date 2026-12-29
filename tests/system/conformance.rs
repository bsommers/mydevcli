//! 02-TC-09

use std::path::{Path, PathBuf};
use std::process::Command;

fn golden() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts/fixtures/golden")
}

fn run(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_mcli-conformance"))
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

fn check(command: &str, path: &Path) -> (Option<i32>, String) {
    run(&[command, path.to_str().unwrap()])
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A copy of the golden pack with one change, and the findings expected from it.
fn broken(change: impl Fn(&Path), expect: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("pack");
    copy(&golden().join("pack"), &pack);
    change(&pack);
    let (code, out) = check("validate-pack", &pack);
    assert_eq!(code, Some(1), "{out}");
    for e in expect {
        assert!(out.contains(e), "{e}: {out}");
    }
}

fn edit(pack: &Path, from: &str, to: &str) {
    let manifest = pack.join("mcli-pack.yaml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains(from), "{from}");
    std::fs::write(manifest, text.replace(from, to)).unwrap();
}

#[test]
fn golden_path_passes() {
    for (command, path) in [
        ("validate-pack", "pack"),
        ("validate-plugin", "manifest.json"),
        ("validate-telemetry", "telemetry.json"),
    ] {
        let (code, out) = check(command, &golden().join(path));
        assert_eq!(code, Some(0), "{command}: {out}");
    }
}

#[test]
fn each_broken_pack_fails_with_a_finding_per_fault() {
    broken(
        |p| std::fs::remove_file(p.join("rules/no-raw-sql.scm")).unwrap(),
        &["/rules/0/source"],
    );
    broken(|p| edit(p, "class: security", "class: urgent"), &["/class"]);
    // One schema fault and one path fault in the same manifest: both reported.
    broken(
        |p| {
            edit(p, "class: security", "class: urgent");
            edit(p, "fixes/parameterize.yaml", "../escape.yaml");
        },
        &["/class", "/rules/0/remediation"],
    );
    broken(
        |p| std::fs::remove_dir_all(p.join("patterns")).unwrap(),
        &["/patterns/0/params", "/patterns/0/files"],
    );
    broken(
        |p| std::fs::remove_file(p.join("mcli-pack.yaml")).unwrap(),
        &["mcli-pack.yaml"],
    );
}

// 06: a rule the engine cannot compile is a finding.
#[test]
fn a_rule_that_does_not_compile_is_a_finding() {
    broken(
        |p| {
            std::fs::write(
                p.join("rules/no-raw-sql.scm"),
                "(no_such_node) @violation\n",
            )
            .unwrap()
        },
        &["/rules/sec/no-raw-sql"],
    );
}

#[cfg(unix)]
#[test]
fn symlink_leaving_the_pack_is_a_finding() {
    broken(
        |p| {
            let rule = p.join("rules/no-raw-sql.scm");
            std::fs::remove_file(&rule).unwrap();
            std::os::unix::fs::symlink("/etc/hostname", rule).unwrap();
        },
        &["/rules/0/source"],
    );
}

#[test]
fn broken_manifest_and_telemetry_fail() {
    let dir = tempfile::tempdir().unwrap();
    for (command, file, from, to, expect) in [
        (
            "validate-plugin",
            "manifest.json",
            "security_control",
            "toaster",
            "/kind",
        ),
        (
            "validate-telemetry",
            "telemetry.json",
            "claude-code\"",
            "/home/a\"",
            "/actor/surface",
        ),
    ] {
        let text = std::fs::read_to_string(golden().join(file)).unwrap();
        let path = dir.path().join(file);
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
        let (code, out) = check(command, &path);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains(expect), "{out}");
    }
}

#[test]
fn unreadable_input_and_usage_errors_exit_2() {
    assert_eq!(run(&["validate-plugin", "/nonexistent"]).0, Some(2));
    assert_eq!(run(&["validate-nothing"]).0, Some(2));
}

// 14-TC-08
#[test]
fn packs_must_name_known_lower_tier_concepts() {
    let rule = "concepts: [sec:sql-injection]";
    for (to, expect) in [
        ("concepts: [sec:nope]", "unknown concept"),
        ("concepts: [prov:activity]", "tier 2"),
        ("concepts: []", "no concept"),
        ("", "no concept"),
    ] {
        broken(|p| edit(p, rule, to), &["/rules/0/concepts", expect]);
    }
    broken(
        |p| {
            edit(
                p,
                ", concepts: [sec:parameterized-query, payments:customer-record]",
                "",
            )
        },
        &["/patterns/0/concepts"],
    );
    broken(
        |p| edit(p, "ontology_revision:", "# was:"),
        &["/ontology_revision"],
    );
}

#[test]
fn manifests_and_events_are_held_to_the_registry() {
    let dir = tempfile::tempdir().unwrap();
    for (command, file, from, to, expect) in [
        (
            "validate-plugin",
            "manifest.json",
            "sec:sql-injection",
            "sec:nope",
            "/concepts/0",
        ),
        (
            "validate-plugin",
            "manifest.json",
            "\"concepts\"",
            "\"tier4_schemas\"",
            "/concepts",
        ),
        (
            "validate-telemetry",
            "telemetry.json",
            "sec:sql-injection",
            "prov:entity",
            "/concepts/0",
        ),
    ] {
        let text = std::fs::read_to_string(golden().join(file)).unwrap();
        assert!(text.contains(from), "{from}");
        let path = dir.path().join(file);
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
        let (code, out) = check(command, &path);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains(expect), "{out}");
    }
}

/// 06-TC-11: a pack may carry `golden.json`, and `validate-pack` then runs the
/// cases against the pack's own rules and times them.
fn with_golden(golden_json: &str) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("pack");
    copy(&golden().join("pack"), &pack);
    std::fs::create_dir_all(pack.join("golden")).unwrap();
    std::fs::copy(golden().join("input.ts"), pack.join("golden/bad.ts")).unwrap();
    std::fs::write(pack.join("golden/ok.ts"), "export const a = 1;\n").unwrap();
    std::fs::write(pack.join("golden.json"), golden_json).unwrap();
    check("validate-pack", &pack)
}

#[test]
fn a_golden_set_is_run_against_the_pack_rules() {
    let case = |name: &str, file: &str, expect: &str| {
        format!(r#"{{"name":"{name}","path":"src/a.ts","file":"{file}","expect":{expect}}}"#)
    };
    let good = format!(
        r#"{{"cases":[{},{}]}}"#,
        case("raw sql", "golden/bad.ts", r#"["sec/no-raw-sql"]"#),
        case("clean", "golden/ok.ts", "[]")
    );
    let (code, out) = with_golden(&good);
    assert_eq!(code, Some(0), "{out}");

    // A case that reports other rules than it lists is a finding.
    let wrong = format!(r#"{{"cases":[{}]}}"#, case("clean", "golden/bad.ts", "[]"));
    let (code, out) = with_golden(&wrong);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("/golden.json") && out.contains("clean: reported"),
        "{out}"
    );
}

#[test]
fn a_bad_golden_set_is_a_finding() {
    for (json, expect) in [
        ("not json", "not JSON"),
        (r#"{"cases":[]}"#, "`cases` must hold"),
        (
            r#"{"cases":[{"name":"n","path":"../x.ts","file":"golden/ok.ts","expect":[]}]}"#,
            "without `..`",
        ),
        (
            r#"{"cases":[{"name":"n","path":"a.ts","file":"../input.ts","expect":[]}]}"#,
            "missing or outside the pack",
        ),
        (
            r#"{"cases":[{"name":"n","path":"a.ts","file":"golden/ok.ts"}]}"#,
            "`expect` must be a list",
        ),
    ] {
        let (code, out) = with_golden(json);
        assert_eq!(code, Some(1), "{json}: {out}");
        assert!(out.contains(expect), "{json}: {out}");
    }
}
