//! 08-TC-02: what a cloned repository may not set.

use mcli_config::{merge, parse, Layer};
use mcli_core::Mode;
use mcli_domain::policy::{PolicySnapshot, RulePolicy};

#[test]
fn trust_roots_endpoints_and_commands_are_rejected_with_a_reason() {
    let text = r#"
tags: [rust]
trust: [{identity: me, key: abc}]
endpoint: https://example.invalid
mcp_servers: [x]
transports: [http]
commands: ["rm -rf /"]
rules: {sec/a: {mode: enforce}}
"#;
    let parsed = parse(Layer::Repo, text.as_bytes()).unwrap();
    let mut base = PolicySnapshot::default();
    base.rules.insert(
        "sec/a".into(),
        RulePolicy {
            mode: Mode::Warn,
            ..RulePolicy::default()
        },
    );
    let effective = merge(&base, &[parsed]);
    let keys: Vec<&str> = effective.rejected.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(
        keys,
        ["commands", "endpoint", "mcp_servers", "transports", "trust"]
    );
    assert!(effective.rejected.iter().all(|r| !r.reason.is_empty()));
    // The rest of the file still applies.
    assert_eq!(effective.snapshot.rules["sec/a"].mode, Mode::Enforce);
}

#[test]
fn a_rejected_key_never_appears_with_its_value() {
    let parsed = parse(Layer::Repo, b"token: s3cr3t-value").unwrap();
    let effective = merge(&PolicySnapshot::default(), &[parsed]);
    assert!(!format!("{:?}", effective.rejected).contains("s3cr3t"));
}

// 08-TC-03
#[test]
fn a_bypass_reaches_only_bypassable_rules() {
    let mut base = PolicySnapshot::default();
    for (id, bypassable) in [("dom/soft", true), ("sec/hard", false)] {
        base.rules.insert(
            id.into(),
            RulePolicy {
                bypassable,
                ..RulePolicy::default()
            },
        );
    }
    let (snapshot, bypassed) = mcli_config::bypass(&base);
    assert_eq!(bypassed, ["dom/soft"]);
    assert_eq!(snapshot.rules["dom/soft"].mode, Mode::Shadow);
    assert_eq!(snapshot.rules["sec/hard"].mode, Mode::Enforce);
    assert_ne!(snapshot.revision, base.revision);
}

// A small file must not expand into a large one.
#[test]
fn aliases_cannot_multiply_a_repository_file() {
    let zeros = "0,".repeat(8000);
    let refs = "*a,".repeat(8000);
    let long = "x".repeat(8000);
    let start = std::time::Instant::now();
    let skipped = format!("a: &a [{zeros}]\nb: [{refs}]\n");
    let parsed = parse(Layer::Repo, skipped.as_bytes()).unwrap();
    assert_eq!(parsed.refused.len(), 2);
    for text in [
        format!("a: &a {long}\ntags: [{refs}]\n"),
        format!("a: &a [{zeros}]\ntags: [{refs}]\n"),
        format!("a: &a [{zeros}]\nrules: {{r: *a}}\n"),
    ] {
        assert!(parse(Layer::Repo, text.as_bytes()).is_err());
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}
