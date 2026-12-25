//! Plan 08: layered configuration.

use mcli_config::{merge, parse, Layer};
use mcli_contracts::OnUnavailable;
use mcli_core::Mode;
use mcli_domain::policy::{PolicySnapshot, RulePolicy};

const MODES: [(&str, Mode); 4] = [
    ("off", Mode::Off),
    ("shadow", Mode::Shadow),
    ("warn", Mode::Warn),
    ("enforce", Mode::Enforce),
];
const FALLBACKS: [(&str, OnUnavailable, u8); 4] = [
    ("skip", OnUnavailable::Skip, 0),
    ("warn", OnUnavailable::Warn, 1),
    ("use_cached", OnUnavailable::UseCached, 2),
    ("fail_closed", OnUnavailable::FailClosed, 3),
];

fn base(rule: RulePolicy) -> PolicySnapshot {
    let mut snapshot = PolicySnapshot::default();
    snapshot.rules.insert("sec/a".into(), rule);
    snapshot
}

fn doc(layer: Layer, yaml: &str) -> mcli_config::Parsed {
    parse(layer, yaml.as_bytes()).unwrap()
}

fn rank(on: OnUnavailable) -> u8 {
    FALLBACKS.iter().find(|f| f.1 == on).unwrap().2
}

fn not_looser(a: &RulePolicy, b: &RulePolicy) -> bool {
    a.mode >= b.mode
        && rank(a.on_unavailable) >= rank(b.on_unavailable)
        && (!a.bypassable || b.bypassable)
        && (!a.downgradable || b.downgradable)
}

// 08-TC-01: every base against every repo and local override.
#[test]
fn repo_and_local_layers_never_loosen() {
    for (_, base_mode) in MODES {
        for (_, base_on, _) in FALLBACKS {
            for flags in [false, true] {
                let rule = RulePolicy {
                    mode: base_mode,
                    on_unavailable: base_on,
                    bypassable: flags,
                    downgradable: flags,
                    ..RulePolicy::default()
                };
                let base = base(rule.clone());
                for (repo_mode, _) in MODES {
                    for (local_on, _, _) in FALLBACKS {
                        for want in [false, true] {
                            let repo = doc(
                                Layer::Repo,
                                &format!(
                                    "rules: {{sec/a: {{mode: {repo_mode}, bypassable: {want}}}}}"
                                ),
                            );
                            let local = doc(
                                Layer::Local,
                                &format!("rules: {{sec/a: {{on_unavailable: {local_on}, downgradable: {want}, mode: off}}}}"),
                            );
                            let effective = merge(&base, &[repo, local]);
                            let got = &effective.snapshot.rules["sec/a"];
                            assert!(not_looser(got, &rule), "{got:?} is looser than {rule:?}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_tighter_value_applies_and_names_its_layer() {
    let base = base(RulePolicy {
        mode: Mode::Shadow,
        ..RulePolicy::default()
    });
    let local = doc(Layer::Local, "rules: {sec/a: {mode: enforce}}");
    let effective = merge(&base, &[local]);
    assert_eq!(effective.snapshot.rules["sec/a"].mode, Mode::Enforce);
    assert_eq!(effective.set_by["rules.sec/a.mode"], Layer::Local);
    assert!(effective.rejected.is_empty(), "{:?}", effective.rejected);
    assert_ne!(effective.snapshot.revision, base.revision);
}

#[test]
fn a_looser_value_is_listed_with_its_reason() {
    let base = base(RulePolicy::default());
    let effective = merge(&base, &[doc(Layer::Local, "rules: {sec/a: {mode: warn}}")]);
    assert_eq!(effective.snapshot, base);
    let [rejection] = &effective.rejected[..] else {
        panic!("{:?}", effective.rejected)
    };
    assert_eq!(rejection.key, "rules.sec/a.mode");
    assert_eq!(rejection.layer, Layer::Local);
    assert!(rejection.reason.contains("loosen"), "{}", rejection.reason);
}

#[test]
fn an_org_layer_may_loosen_and_the_order_of_arguments_does_not_matter() {
    let base = base(RulePolicy::default());
    let org = doc(Layer::Org, "rules: {sec/a: {mode: warn}}");
    let local = doc(Layer::Local, "rules: {sec/a: {mode: shadow}}");
    for layers in [[org.clone(), local.clone()], [local, org]] {
        let effective = merge(&base, &layers);
        assert_eq!(effective.snapshot.rules["sec/a"].mode, Mode::Warn);
        assert_eq!(effective.set_by["rules.sec/a.mode"], Layer::Org);
    }
}

#[test]
fn a_rule_that_does_not_exist_is_reported() {
    let effective = merge(
        &base(RulePolicy::default()),
        &[doc(Layer::Local, "rules: {sec/none: {mode: enforce}}")],
    );
    assert_eq!(effective.rejected[0].key, "rules.sec/none");
}

#[test]
fn an_empty_document_changes_nothing() {
    let base = base(RulePolicy::default());
    for text in ["", "# nothing\n", "{}"] {
        assert_eq!(merge(&base, &[doc(Layer::Local, text)]).snapshot, base);
    }
}

#[test]
fn a_document_that_cannot_be_read_as_config_is_an_error() {
    for text in [
        "rules: [",
        "- a\n- b\n",
        "rules: {sec/a: {mode: strict}}",
        "rules: {sec/a: {mod: enforce}}",
        "tags: nope",
    ] {
        assert!(parse(Layer::Local, text.as_bytes()).is_err(), "{text:?}");
    }
}

// 08-TC-15: org may loosen; repo and local then only tighten what org left.
#[test]
fn org_loosens_and_the_others_tighten_only_from_there() {
    let base = base(RulePolicy {
        mode: Mode::Enforce,
        on_unavailable: OnUnavailable::FailClosed,
        ..RulePolicy::default()
    });
    let org = mcli_config::parse_org(
        b"apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\n\
          rules: {sec/a: {mode: warn, on_unavailable: warn, bypassable: true, downgradable: true}}\n\
          require_packs: [{name: org-security, min_version: 2.1.0}]\n",
    )
    .unwrap()
    .layer;
    let looser = "rules: {sec/a: {mode: off, on_unavailable: skip}}\nrequire_packs: []";
    let layers = [
        doc(Layer::Local, looser),
        doc(Layer::Repo, looser),
        org.clone(),
    ];
    let effective = merge(&base, &layers);
    let rule = &effective.snapshot.rules["sec/a"];
    assert_eq!(rule.mode, Mode::Warn);
    assert_eq!(rule.on_unavailable, OnUnavailable::Warn);
    assert!(rule.bypassable && rule.downgradable);
    for field in ["mode", "on_unavailable", "bypassable", "downgradable"] {
        assert_eq!(
            effective.set_by[&format!("rules.sec/a.{field}")],
            Layer::Org
        );
    }
    for layer in [Layer::Repo, Layer::Local] {
        for key in [
            "rules.sec/a.mode",
            "rules.sec/a.on_unavailable",
            "require_packs",
        ] {
            let refused = |r: &mcli_config::Rejection| r.layer == layer && r.key == key;
            assert!(effective.rejected.iter().any(refused), "{layer:?} {key}");
        }
    }
    let required = mcli_config::required_packs(&layers);
    assert_eq!(required.len(), 1);
    assert_eq!(required[0].name, "org-security");

    // Between what org allows and what the packs had is a tightening.
    let local = doc(
        Layer::Local,
        "rules: {sec/a: {mode: enforce, bypassable: false}}",
    );
    let effective = merge(&base, &[org, local]);
    assert_eq!(effective.snapshot.rules["sec/a"].mode, Mode::Enforce);
    assert!(!effective.snapshot.rules["sec/a"].bypassable);
    assert_eq!(effective.set_by["rules.sec/a.mode"], Layer::Local);
    assert_eq!(effective.set_by["rules.sec/a.on_unavailable"], Layer::Org);
}

#[test]
fn lineage_retention_is_the_local_layers_alone() {
    use mcli_config::{parse, Layer};
    let text = b"lineage:\n  retention_days: 30\n";
    let local = parse(Layer::Local, text).unwrap();
    assert_eq!(local.doc.lineage_retention_days, Some(30));
    assert!(local.refused.is_empty());
    for layer in [Layer::Repo, Layer::Org] {
        let other = parse(layer, text).unwrap();
        assert_eq!(other.doc.lineage_retention_days, None, "{layer:?}");
        assert_eq!(other.refused.len(), 1);
        assert_eq!(other.refused[0].key, "lineage");
    }
    assert!(parse(Layer::Local, b"lineage:\n  retention_days: -1\n").is_err());
    assert!(parse(Layer::Local, b"lineage:\n  other: 1\n").is_err());
}
