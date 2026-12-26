#[path = "../support/packs.rs"]
mod support;

use mcli_core::Mode;
use mcli_packs::{compose, ConflictKind};
use support::*;

// 07-TC-02
#[test]
fn a_domain_pack_cannot_turn_a_security_rule_off() {
    let w = World::new();
    let mut sec = pack("org/sec", "1.0.0", "security");
    sec.rules = &[("secrets", "enforce", "")];
    let mut dom = pack("org/dom", "99.0.0", "domain");
    dom.rules = &[("secrets", "off", "bypassable: true\ndowngradable: true")];
    let (snapshot, conflicts) = compose(&[w.verified(&dom), w.verified(&sec)]);
    let rule = &snapshot.rules["secrets"];
    assert_eq!(rule.mode, Mode::Enforce);
    assert!(!rule.bypassable && !rule.downgradable);
    assert_eq!(rule.priority, 100);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].kind, ConflictKind::WeakeningIgnored);
    assert_eq!(conflicts[0].loser, "org/dom@99.0.0");
    assert_eq!(conflicts[0].rule_id, "secrets");
}
