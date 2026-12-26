//! 06-TC-01, 02, 03, 05, 10, and `validate`.

#[path = "../support/engine/mod.rs"]
mod support;

use mcli_contracts::Trigger;
use mcli_core::{Decision, Mode};
use mcli_domain::host::Evaluator;
use mcli_engine::{validate, TreeSitterEvaluator};
use support::*;

fn lines(response: &mcli_contracts::HookEvalResponse) -> Vec<(&str, u64)> {
    response
        .findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.line.unwrap()))
        .collect()
}

fn all_rules() -> std::sync::Arc<mcli_domain::policy::PolicySnapshot> {
    snapshot([
        ("ts/sql", rule("typescript", TS_SQL, None)),
        ("ts/pii", rule("typescript", TS_PII, None)),
        ("py/sql", rule("python", PY_SQL, None)),
        ("py/pii", rule("python", PY_PII, None)),
        ("go/sql", rule("go", GO_SQL, None)),
        ("go/pii", rule("go", GO_PII, None)),
    ])
}

// 06-TC-01
#[test]
fn violations_are_found_on_the_right_line_in_three_languages() {
    let cases = [
        (
            "a.ts",
            "// x\nconsole.log(user.email);\ndb.query(\"a = '\" + id + \"'\");\n",
            [("ts/pii", 2), ("ts/sql", 3)],
        ),
        (
            "src/a.py",
            "# x\nlogger.info(user.ssn)\n\ncur.execute(\"a = \" + id)\n",
            [("py/pii", 2), ("py/sql", 4)],
        ),
        (
            "a.go",
            "package a\nfunc f() {\n\tlog.Println(u.Email)\n\tdb.Query(\"a = \" + id)\n}\n",
            [("go/pii", 3), ("go/sql", 4)],
        ),
    ];
    for (path, content, expected) in cases {
        let r = eval(all_rules(), write(path, content));
        assert_eq!(lines(&r), expected, "{path}");
        assert_eq!(r.decision, Decision::Deny, "{path}");
        assert!(r.degraded.is_empty(), "{path}");
        assert_eq!(r.findings[0].path.as_deref(), Some(path));
    }
}

#[test]
fn tsx_uses_the_typescript_rules() {
    let r = eval(
        all_rules(),
        write("a.tsx", "const a = <p/>;\nconsole.log(email);\n"),
    );
    assert_eq!(lines(&r), [("ts/pii", 2)]);
}

// 06-TC-02
#[test]
fn safe_look_alikes_are_not_findings() {
    let cases = [
        (
            "a.ts",
            "// db.query(\"a\" + id); console.log(email)\nconst s = 'db.query(\"a\" + id)';\n\
             db.query(\"a = $1\", [id]);\nconsole.log(redact(user.email));\n",
        ),
        (
            "a.py",
            "# cur.execute(\"a\" + id)\ns = 'logger.info(ssn)'\ncur.execute(\"a = %s\", (id,))\n",
        ),
        (
            "a.go",
            "package a\n// db.Query(\"a\" + id)\nfunc f() {\n\tdb.Query(\"a = $1\", id)\n}\n",
        ),
        ("notes.txt", "db.query(\"a\" + id)\n"),
    ];
    for (path, content) in cases {
        let r = eval(all_rules(), write(path, content));
        assert!(r.findings.is_empty(), "{path}: {:?}", r.findings);
        assert!(r.degraded.is_empty(), "{path}");
        assert_eq!(r.decision, Decision::Allow, "{path}");
    }
}

// 06-TC-03
#[test]
fn each_mode_against_the_same_violation() {
    for (mode, decision, shown) in [
        (Mode::Off, Decision::Allow, 0),
        (Mode::Shadow, Decision::Allow, 0),
        (Mode::Warn, Decision::Allow, 1),
        (Mode::Enforce, Decision::Deny, 1),
    ] {
        let snap = snapshot([("r", with_mode(rule("typescript", TS_SQL, None), mode))]);
        let req = write("a.ts", "db.query(\"a\" + id);\n");
        // The evaluator itself reports in every mode but `off`.
        let found = TreeSitterEvaluator::default()
            .evaluate(&req, &context(snap.clone()))
            .unwrap();
        assert_eq!(found.len(), usize::from(mode != Mode::Off), "{mode:?}");
        let r = eval(snap, req);
        assert_eq!(r.decision, decision, "{mode:?}");
        assert_eq!(r.findings.len(), shown, "{mode:?}");
    }
}

#[test]
fn a_rule_runs_only_for_its_triggers() {
    let mut policy = rule("typescript", TS_SQL, None);
    policy.triggers = vec![Trigger::PostToolUse];
    let r = eval(
        snapshot([("r", policy)]),
        write("a.ts", "db.query(\"a\" + id);\n"),
    );
    assert!(r.findings.is_empty());
}

fn template(to: &str) -> String {
    format!("capture: violation\nreplace_template: '{to}'\n")
}

// 06-TC-05
#[test]
fn of_two_overlapping_patches_the_higher_priority_wins() {
    let mut security = rule("typescript", TS_SQL, Some(&template("safe()")));
    security.priority = 100;
    let mut platform = rule("typescript", TS_SQL, Some(&template("other()")));
    platform.priority = 200;
    // The lower number wins even when its id sorts last.
    let snap = snapshot([("z/security", security), ("a/platform", platform)]);
    let found = TreeSitterEvaluator::default()
        .evaluate(&write("a.ts", "db.query(\"a\" + id);\n"), &context(snap))
        .unwrap();
    let of = |id: &str| found.iter().find(|f| f.report.rule_id == id).unwrap();
    let patch = of("z/security").patch.as_ref().unwrap();
    assert!(patch.unified_diff.contains("+db.query(safe());\n"));
    assert!(!patch.unified_diff.contains("other()"));
    assert!(of("a/platform").patch.is_none());
}

#[test]
fn patches_that_do_not_overlap_are_one_patch() {
    let snap = snapshot([
        ("sql", rule("typescript", TS_SQL, Some(&template("q")))),
        (
            "pii",
            rule(
                "typescript",
                TS_PII,
                Some(&template("redact({{violation}})")),
            ),
        ),
    ]);
    let r = eval(
        snap,
        write("a.ts", "db.query(\"a\" + id);\nconsole.log(email);\n"),
    );
    assert_eq!(r.decision, Decision::Patch);
    let diff = r.patch.unwrap().unified_diff;
    assert!(diff.contains("+db.query(q);\n"), "{diff}");
    assert!(diff.contains("+console.log(redact(email));\n"), "{diff}");
}

#[test]
fn only_enforced_rules_change_the_patch() {
    let snap = snapshot([
        ("sql", rule("typescript", TS_SQL, Some(&template("q")))),
        (
            "pii",
            with_mode(
                rule("typescript", TS_PII, Some(&template("redacted"))),
                Mode::Shadow,
            ),
        ),
    ]);
    let r = eval(
        snap,
        write("a.ts", "db.query(\"a\" + id);\nconsole.log(email);\n"),
    );
    assert!(!r.patch.unwrap().unified_diff.contains("redacted"));
}

// 06-TC-10
#[test]
fn a_hundred_runs_in_shuffled_load_order_give_identical_bytes() {
    let content = "console.log(email);\ndb.query(\"a = '\" + id + \"'\");\n";
    let mut rules = vec![
        ("a/sql", rule("typescript", TS_SQL, Some(PARAMETERIZE))),
        (
            "b/pii",
            rule(
                "typescript",
                TS_PII,
                Some(&template("redact({{violation}})")),
            ),
        ),
        ("c/sql", rule("typescript", TS_SQL, Some(&template("x")))),
        (
            "d/pii",
            with_mode(rule("typescript", TS_PII, None), Mode::Warn),
        ),
    ];
    let mut first = None;
    let mut seed = 7u64;
    for run in 0..100 {
        for i in (1..rules.len()).rev() {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            rules.swap(i, (seed >> 33) as usize % (i + 1));
        }
        let r = eval(snapshot(rules.clone()), write("a.ts", content));
        assert!(r.degraded.is_empty());
        let bytes = serde_json::to_vec(&r).unwrap();
        assert_eq!(
            *first.get_or_insert_with(|| bytes.clone()),
            bytes,
            "run {run}"
        );
    }
}

#[test]
fn validate_names_every_rule_that_cannot_run() {
    assert!(validate(&all_rules()).is_empty());
    let snap = snapshot([
        (
            "bad-query",
            rule("typescript", "(nonsense) @violation", None),
        ),
        (
            "no-capture",
            rule("typescript", "(program) @a (identifier) @b", None),
        ),
        ("bad-language", rule("cobol", "(program) @violation", None)),
        (
            "bad-predicate",
            rule(
                "typescript",
                "((program) @violation (#is? @violation x))",
                None,
            ),
        ),
        (
            "bad-fix",
            rule(
                "typescript",
                TS_SQL,
                Some("capture: nothing\nreplace_template: x"),
            ),
        ),
        (
            "bad-placeholder",
            rule(
                "typescript",
                TS_SQL,
                Some("capture: violation\nreplace_template: '{{gone}}'"),
            ),
        ),
        (
            "bad-action",
            rule("typescript", TS_SQL, Some("action: rewrite_everything")),
        ),
        ("good", rule("typescript", TS_SQL, Some(PARAMETERIZE))),
        (
            "golden",
            rule("typescript", GOLDEN_QUERY, Some(PARAMETERIZE)),
        ),
    ]);
    let failed: Vec<_> = validate(&snap).into_iter().map(|e| e.rule_id).collect();
    assert_eq!(
        failed,
        [
            "bad-action",
            "bad-fix",
            "bad-language",
            "bad-placeholder",
            "bad-predicate",
            "bad-query",
            "no-capture"
        ]
    );
}

#[test]
fn a_broken_enforced_rule_degrades_but_a_broken_shadow_rule_blocks_nothing() {
    let broken = rule("typescript", "(nonsense) @violation", None);
    let req = write("a.ts", "f();\n");
    let r = eval(snapshot([("x", broken.clone())]), req.clone());
    assert_eq!(r.degraded, ["treesitter"]);
    assert_eq!(r.decision, Decision::Deny);
    let r = eval(snapshot([("x", with_mode(broken, Mode::Shadow))]), req);
    assert!(r.degraded.is_empty());
    assert_eq!(r.decision, Decision::Allow);
}

#[test]
fn a_snapshot_swap_takes_effect_without_rebuilding() {
    let host = host(snapshot([("r", rule("typescript", TS_SQL, None))]));
    let req = write("a.ts", "db.query(\"a\" + id);\n");
    assert_eq!(host.evaluate(req.clone()).decision, Decision::Deny);
    host.replace_snapshot(snapshot([("r", rule("typescript", TS_PII, None))]));
    assert_eq!(host.evaluate(req).decision, Decision::Allow);
}
