//! A parameter or a pattern cannot reach assistant, CI or editor configuration.

#[path = "../support/inject.rs"]
mod inject;
#[path = "../support/packs.rs"]
mod packs;

use inject::{tree, values, Fixture, PatternSpec};
use mcli_inject::ErrorKind;

#[test]
fn a_parameter_without_a_pattern_takes_only_plain_names() {
    let f = Fixture::with(&[(
        "golden/service",
        &[("out.json", "{\"a\": \"{{v}}\"}")],
        Some(r#"{"v": {"required": true}}"#),
    )]);
    for v in [
        "x\", \"hooks\": \"y",
        "a b",
        "a/b",
        "a\nb",
        "{{v}}",
        "",
        &"v".repeat(65),
    ] {
        let e = f.inject(&[("v", v)], ".").expect_err(v);
        assert_eq!(e.kind, ErrorKind::Invalid, "{v:?}: {e}");
    }
    assert!(f.inject(&[("v", "A-z_0.9")], ".").is_ok());
}

#[test]
fn a_default_is_held_to_the_same_rule() {
    let f = Fixture::with(&[(
        "golden/service",
        &[("a", "{{v}}")],
        Some(r#"{"v": {"default": "has \"quotes\""}}"#),
    )]);
    assert!(f.inject(&[], ".").is_err());
}

#[test]
fn configuration_paths_are_never_written() {
    for path in [
        ".claude/settings.json",
        ".Claude/settings.json",
        ".claude.json",
        "sub/.cursor/hooks.json",
        ".gemini/settings.json",
        ".codex/config.toml",
        ".agents/hooks.json",
        ".opencode/plugins/p.js",
        ".pi/extensions/e.ts",
        ".windsurf/hooks.json",
        ".vscode/tasks.json",
        ".IDEA/workspace.xml",
        ".github/workflows/ci.yml",
        ".gitlab-ci.yml",
        ".circleci/config.yml",
        ".husky/pre-commit",
        ".devcontainer/devcontainer.json",
        ".mcp.json",
        ".MCLI.yaml",
        "CLAUDE.md",
        "Claude.Local.md",
        "sub/agents.MD",
        "Gemini.md",
        ".cur\u{17f}or/hooks.json",
    ] {
        let patterns: &[PatternSpec] = &[("golden/service", &[(path, "x")], None)];
        let f = Fixture::with(patterns);
        assert!(f.inject(&[], ".").is_err(), "{path}");
        assert_eq!(tree(&f.root).len(), 1, "only .git");
    }
}

#[test]
fn a_target_in_configuration_is_refused() {
    let f = Fixture::new();
    std::fs::create_dir_all(f.root.join(".github")).unwrap();
    std::os::unix::fs::symlink(".github", f.root.join("ci")).unwrap();
    for target in [".claude", ".Claude/x", "a/.github", ".vscode", "ci"] {
        assert!(f.inject(&[("name", "x")], target).is_err(), "{target}");
    }
}

#[test]
fn a_root_that_is_configuration_is_refused() {
    let f = Fixture::new();
    // With and without being a repository of its own.
    for (root, repo) in [
        (".claude", false),
        (".github/x", false),
        ("d/.claude", true),
    ] {
        let root = f.root.join(root);
        std::fs::create_dir_all(&root).unwrap();
        if repo {
            std::fs::create_dir_all(root.join(".git")).unwrap();
        }
        let params = values(&[("name", "x")]);
        let plan = f.catalog.inject("golden/service", &params, &root, ".");
        assert!(plan.is_err(), "{}", root.display());
    }
    // A worktree kept under one is an ordinary repository.
    let tree = f.root.join(".claude/worktrees/w");
    std::fs::create_dir_all(tree.join(".git")).unwrap();
    let params = values(&[("name", "x")]);
    assert!(f
        .catalog
        .inject("golden/service", &params, &tree, ".")
        .is_ok());
}
