//! 06-TC-04: the golden patch, applying it, and what `apply` refuses.

#[path = "../support/engine/mod.rs"]
mod support;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::Command;

use mcli_contracts::{FileStatus, HookEvalResponse, Patch, Payload, StagedFile, Trigger};
use mcli_core::Decision;
use mcli_engine::patch::{apply, ApplyError};
use support::*;

const INPUT: &str = include_str!("../../contracts/fixtures/golden/input.ts");

fn golden() -> HookEvalResponse {
    serde_json::from_str(include_str!(
        "../../contracts/fixtures/golden/response.json"
    ))
    .unwrap()
}

fn fixing(query: &str) -> std::sync::Arc<mcli_domain::policy::PolicySnapshot> {
    snapshot([(
        "sec/no-raw-sql",
        rule("typescript", query, Some(PARAMETERIZE)),
    )])
}

fn patch_for(path: &str, content: &str) -> Patch {
    eval(fixing(GOLDEN_QUERY), write(path, content))
        .patch
        .expect("a patch")
}

#[test]
fn the_golden_request_gets_the_golden_patch() {
    let r = eval(fixing(GOLDEN_QUERY), write("src/users.ts", INPUT));
    let golden = golden();
    assert_eq!(r.decision, Decision::Patch);
    assert_eq!(r.patch, golden.patch);
    assert_eq!(r.findings[0].line, golden.findings[0].line);
}

#[test]
fn an_absolute_path_under_the_workspace_patches_as_relative() {
    let patch = patch_for("/work/shop/src/users.ts", INPUT);
    assert_eq!(Some(patch), golden().patch);
}

#[test]
fn an_applied_patch_is_clean_and_the_second_patch_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("src/users.ts");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, INPUT).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

    let patch = patch_for("src/users.ts", INPUT);
    assert_eq!(
        apply(dir.path(), &patch).unwrap(),
        file.canonicalize().unwrap()
    );
    let fixed = fs::read_to_string(&file).unwrap();
    assert!(fixed.contains("= $1\", [id]);"), "{fixed}");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);

    let again = eval(fixing(GOLDEN_QUERY), write("src/users.ts", &fixed));
    assert_eq!(again.decision, Decision::Allow);
    assert!(again.findings.is_empty() && again.patch.is_none());
    // The same patch no longer matches its base.
    assert!(matches!(
        apply(dir.path(), &patch),
        Err(ApplyError::BaseChanged)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), fixed);
}

#[test]
fn line_endings_bom_and_a_missing_final_newline_survive() {
    let dir = tempfile::tempdir().unwrap();
    for content in [
        "\u{feff}db.query(\"a = \" + id);\r\nf();\r\n",
        "db.query(\"a = \" + id);",
        "\u{feff}db.query(\"é = \" + id);\n\n",
    ] {
        fs::write(dir.path().join("a.ts"), content).unwrap();
        apply(dir.path(), &patch_for("a.ts", content)).unwrap();
        let fixed = fs::read_to_string(dir.path().join("a.ts")).unwrap();
        let expected = content.replace("\" + id);", "$1\", [id]);");
        assert_eq!(fixed, expected, "{content:?}");
    }
}

#[test]
fn apply_refuses_to_leave_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("a.ts");
    fs::write(&target, INPUT).unwrap();
    let root = dir.path().join("ws");
    fs::create_dir_all(root.join(".git")).unwrap();
    symlink(outside.path(), root.join("linked")).unwrap();
    symlink(&target, root.join("file.ts")).unwrap();
    fs::write(root.join(".git/a.ts"), INPUT).unwrap();

    let good = patch_for("a.ts", INPUT);
    let named = |name: &str| Patch {
        unified_diff: good
            .unified_diff
            .replace("a/a.ts", &format!("a/{name}"))
            .replace("b/a.ts", &format!("b/{name}")),
        base_sha256: good.base_sha256.clone(),
    };
    let up = format!(
        "../{}/a.ts",
        outside.path().file_name().unwrap().to_str().unwrap()
    );
    for name in [
        "linked/a.ts",
        "file.ts",
        up.as_str(),
        target.to_str().unwrap(),
        ".git/a.ts",
    ] {
        assert!(
            matches!(apply(&root, &named(name)), Err(ApplyError::Refused(_))),
            "{name}"
        );
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), INPUT);
    let outside_request = patch_for_outside(target.to_str().unwrap());
    assert!(outside_request.is_none(), "no patch for a file outside");
}

fn patch_for_outside(path: &str) -> Option<Patch> {
    eval(fixing(GOLDEN_QUERY), write(path, INPUT)).patch
}

#[test]
fn a_damaged_diff_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.ts"), INPUT).unwrap();
    let mut patch = patch_for("a.ts", INPUT);
    patch.unified_diff = patch.unified_diff.replace("export", "import");
    assert!(matches!(
        apply(dir.path(), &patch),
        Err(ApplyError::Malformed(_))
    ));
    assert_eq!(fs::read_to_string(dir.path().join("a.ts")).unwrap(), INPUT);
}

#[test]
fn what_cannot_be_parameterized_safely_gets_no_patch() {
    for content in [
        // Not a value position.
        "db.query(\"SELECT * FROM \" + table);\n",
        // Inside a quoted SQL string.
        "db.query(\"a LIKE '%\" + q + \"%'\");\n",
        // Two values back to back.
        "db.query(\"a = \" + x + y);\n",
        // Another argument already follows.
        "db.query(\"a = \" + x, opts);\n",
        "db.query(`a = ` + x);\n",
        "db.query(\"a = $1 AND b = \" + x, );\n",
    ] {
        let r = eval(fixing(GOLDEN_QUERY), write("a.ts", content));
        assert_eq!(r.findings.len(), 1, "{content}");
        assert_eq!(r.decision, Decision::Deny, "{content}");
        assert!(r.patch.is_none(), "{content}");
    }
}

#[test]
fn a_fix_that_breaks_syntax_or_does_not_fix_is_dropped() {
    for to in ["(((", "\"a\" + id"] {
        let fix = format!("capture: violation\nreplace_template: '{to}'\n");
        let snap = snapshot([("r", rule("typescript", TS_SQL, Some(&fix)))]);
        let r = eval(snap, write("a.ts", "db.query(\"x\" + y);\n"));
        assert_eq!(r.findings.len(), 1, "{to}");
        assert!(r.patch.is_none(), "{to}");
    }
}

#[test]
fn imports_are_added_once_in_each_language() {
    let cases = [
        (
            "typescript",
            TS_SQL,
            "a.ts",
            "import a from \"a\";\ndb.query(\"x\" + y);\n",
            "import { sql } from \"sql\";",
            "import a from \"a\";\nimport { sql } from \"sql\";\ndb.query(sql);\n",
        ),
        (
            "python",
            PY_SQL,
            "a.py",
            "\"\"\"Doc.\"\"\"\ncur.execute(\"x\" + y)\n",
            "from db import sql",
            "\"\"\"Doc.\"\"\"\nfrom db import sql\ncur.execute(sql)\n",
        ),
        (
            "go",
            GO_SQL,
            "a.go",
            "package a\n\nfunc f() { db.Query(\"x\" + y) }\n",
            "\"example.com/sql\"",
            "package a\nimport \"example.com/sql\"\n\nfunc f() { db.Query(sql) }\n",
        ),
    ];
    for (language, query, path, content, import, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(path), content).unwrap();
        let fix = format!("capture: violation\nreplace_template: sql\nadd_imports: ['{import}']\n");
        let snap = snapshot([("r", rule(language, query, Some(&fix)))]);
        let patch = eval(snap, write(path, content)).patch.expect(language);
        apply(dir.path(), &patch).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(path)).unwrap(),
            expected,
            "{language}"
        );
    }
}

#[test]
fn staged_blobs_are_read_from_the_repository() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .env_remove("GIT_DIR")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(dir.path().join("a.ts"), INPUT).unwrap();
    git(&["add", "a.ts"]);
    let blob_sha = git(&["rev-parse", ":a.ts"]);
    // The working file moves on; the staged content is what is judged.
    fs::write(dir.path().join("a.ts"), "f();\n").unwrap();

    let staged = |sha: String| {
        let mut req = request(Payload::Git {
            staged: vec![
                StagedFile {
                    path: "a.ts".into(),
                    status: FileStatus::Added,
                    blob_sha: sha,
                },
                StagedFile {
                    path: "gone.ts".into(),
                    status: FileStatus::Deleted,
                    blob_sha: "0".repeat(40),
                },
            ],
        });
        req.trigger = Trigger::PreCommit;
        req.workspace_root = dir.path().to_str().unwrap().into();
        req
    };
    let r = eval(fixing(GOLDEN_QUERY), staged(blob_sha));
    assert_eq!(r.findings.len(), 1);
    assert!(r.degraded.is_empty());
    assert!(matches!(
        apply(dir.path(), &r.patch.unwrap()),
        Err(ApplyError::BaseChanged)
    ));
    // A blob that cannot be read is never silently passed.
    let r = eval(fixing(GOLDEN_QUERY), staged("1".repeat(40)));
    assert_eq!(r.degraded, ["treesitter"]);
    assert_eq!(r.decision, Decision::Deny);
}
