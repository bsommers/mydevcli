#[path = "../support/packs.rs"]
mod support;

use mcli_packs::{compose, VerifiedPack};
use support::*;

// 07-TC-01
#[test]
fn every_input_order_gives_the_same_snapshot() {
    let w = World::new();
    let mut spec = [
        pack("org/sec", "1.0.0", "security"),
        pack("org/plat", "1.2.0", "platform"),
        pack("org/dom", "2.0.0", "domain"),
    ];
    spec[0].rules = &[("shared", "warn", ""), ("sec", "enforce", "")];
    spec[1].rules = &[("shared", "enforce", ""), ("plat", "shadow", "")];
    spec[2].rules = &[("shared", "off", ""), ("plat", "enforce", "")];
    let packs: Vec<VerifiedPack> = spec.iter().map(|s| w.verified(s)).collect();

    let (want, want_conflicts) = compose(&packs);
    assert!(want.revision.starts_with("sha256:"));
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let input: Vec<_> = order.iter().map(|&i| packs[i].clone()).collect();
        let (got, conflicts) = compose(&input);
        assert_eq!(got, want);
        assert_eq!(got.revision, want.revision);
        assert_eq!(conflicts, want_conflicts);
    }
    // Lower priority number wins.
    let shared = &want.rules["shared"];
    assert_eq!((shared.priority, shared.mode), (100, mcli_core::Mode::Warn));
    assert_eq!(want.rules["plat"].priority, 200);
    assert_eq!(want.rules.len(), 3);
    assert_eq!(want_conflicts.len(), 3);
}

#[test]
fn rules_carry_engine_body_and_flags() {
    let w = World::new();
    let mut s = pack("org/dom", "1.0.0", "domain");
    s.rules = &[(
        "a",
        "enforce",
        "bypassable: true\ntriggers: [PreToolUse]\nreference: https://example.org/s#1",
    )];
    let (snapshot, conflicts) = compose(&[w.verified(&s)]);
    assert!(conflicts.is_empty());
    let rule = &snapshot.rules["a"];
    assert_eq!(rule.evaluator, "treesitter");
    assert_eq!(
        (rule.priority, rule.bypassable, rule.downgradable),
        (300, true, false)
    );
    assert_eq!(rule.triggers, vec![mcli_contracts::Trigger::PreToolUse]);
    let body = rule.body.as_ref().unwrap();
    assert_eq!(body.language.as_deref(), Some("rust"));
    assert_eq!(body.source, b"; org/dom 1.0.0\n");
    assert_eq!(body.remediation.as_deref(), Some("fix it\n"));
    // What `explain` names as the source.
    assert_eq!(body.pack, "org/dom@1.0.0");
    assert_eq!(body.reference.as_deref(), Some("https://example.org/s#1"));
}

#[test]
fn equal_priority_keeps_the_strictest_settings() {
    let w = World::new();
    let mut a = pack("org/a", "1.0.0", "security");
    a.rules = &[("x", "enforce", "")];
    let mut b = pack("org/b", "9.0.0", "security");
    b.rules = &[("x", "warn", "bypassable: true\ndowngradable: true")];
    let (snapshot, conflicts) = compose(&[w.verified(&b), w.verified(&a)]);
    let x = &snapshot.rules["x"];
    assert_eq!(x.mode, mcli_core::Mode::Enforce);
    assert!(!x.bypassable && !x.downgradable);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].winner, "org/a@1.0.0");

    b.rules = &[("x", "enforce", "")];
    let (snapshot, _) = compose(&[w.verified(&a), w.verified(&b)]);
    assert_eq!(
        snapshot.rules["x"].body.as_ref().unwrap().source,
        b"; org/b 9.0.0\n"
    );
}
