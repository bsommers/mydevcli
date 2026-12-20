//! Merging verified packs into one snapshot. Pure and order independent (G7).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mcli_contracts::{Engine, OnUnavailable, PackClass, Rule, RuleMode};
use mcli_core::Mode;
use mcli_domain::policy::{PolicySnapshot, RuleBody, RulePolicy};
use sha2::{Digest, Sha256};

use crate::bundle::hex;
use crate::sign::VerifiedPack;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConflictKind {
    /// Another definition of the rule was used.
    Overridden,
    /// The unused definition asked for weaker settings.
    WeakeningIgnored,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Conflict {
    pub rule_id: String,
    /// `name@version` of the pack whose rule is used.
    pub winner: String,
    pub loser: String,
    pub kind: ConflictKind,
}

fn priority(class: PackClass) -> u32 {
    match class {
        PackClass::Security => 100,
        PackClass::Platform => 200,
        PackClass::Domain => 300,
        // Never composed; last if it ever were.
        PackClass::Org => u32::MAX,
    }
}

fn mode(mode: RuleMode) -> Mode {
    match mode {
        RuleMode::Off => Mode::Off,
        RuleMode::Shadow => Mode::Shadow,
        RuleMode::Warn => Mode::Warn,
        RuleMode::Enforce => Mode::Enforce,
    }
}

fn strictness(on: OnUnavailable) -> u8 {
    match on {
        OnUnavailable::Skip => 0,
        OnUnavailable::Warn => 1,
        OnUnavailable::UseCached => 2,
        OnUnavailable::FailClosed => 3,
    }
}

struct Candidate<'a> {
    pack: &'a VerifiedPack,
    version: semver::Version,
    rule: &'a Rule,
}

impl Candidate<'_> {
    fn priority(&self) -> u32 {
        priority(self.pack.manifest().class)
    }

    fn weaker_than(&self, used: &RulePolicy) -> bool {
        mode(self.rule.default_mode) < used.mode
            || (self.rule.bypassable == Some(true) && !used.bypassable)
            || (self.rule.downgradable == Some(true) && !used.downgradable)
            || strictness(self.rule.on_unavailable) < strictness(used.on_unavailable)
    }
}

/// The snapshot and, per rule id, the pack that supplied the rule.
pub(crate) fn merge(
    packs: &[&VerifiedPack],
    protected: &BTreeSet<String>,
) -> (PolicySnapshot, Vec<Conflict>, BTreeMap<String, String>) {
    let mut by_id: BTreeMap<&str, Vec<Candidate>> = BTreeMap::new();
    // The organisation document is applied as its own layer, not as a pack.
    for &pack in packs
        .iter()
        .filter(|p| p.manifest().class != PackClass::Org)
    {
        for rule in &pack.manifest().rules {
            by_id.entry(&rule.id).or_default().push(Candidate {
                pack,
                // Checked when the pack was verified.
                version: semver::Version::parse(&pack.manifest().version)
                    .expect("verified version"),
                rule,
            });
        }
    }

    let mut snapshot = PolicySnapshot::default();
    let mut conflicts = Vec::new();
    let mut owners = BTreeMap::new();
    for (id, mut all) in by_id {
        // Best first: protected packs, then priority, then strictest mode, then higher version; name
        // and digest only make ties deterministic.
        let protects = |c: &Candidate| protected.contains(c.pack.digest());
        all.sort_by(|a, b| {
            protects(b)
                .cmp(&protects(a))
                .then_with(|| a.priority().cmp(&b.priority()))
                .then_with(|| mode(b.rule.default_mode).cmp(&mode(a.rule.default_mode)))
                .then_with(|| b.version.cmp(&a.version))
                .then_with(|| a.pack.manifest().name.cmp(&b.pack.manifest().name))
                .then_with(|| a.pack.digest().cmp(b.pack.digest()))
        });
        let best = &all[0];
        let mut used = policy(best);
        // Packs of equal priority may tighten one another, never loosen. A
        // protected rule keeps its body; an unprotected pack that ranks as high
        // or higher may only make its settings stricter.
        let held = protects(best);
        for candidate in &all[1..] {
            let outsider = held && !protects(candidate);
            let applies = match outsider {
                true => candidate.priority() <= best.priority(),
                false => candidate.priority() == best.priority(),
            };
            if !applies {
                continue;
            }
            let other = policy(candidate);
            if outsider {
                used.mode = used.mode.max(other.mode);
            }
            used.bypassable &= other.bypassable;
            used.downgradable &= other.downgradable;
            used.severity = stricter_severity(used.severity, other.severity);
            if strictness(other.on_unavailable) > strictness(used.on_unavailable) {
                used.on_unavailable = other.on_unavailable;
            }
            if used.triggers.is_empty() || other.triggers.is_empty() {
                used.triggers.clear();
            } else {
                for t in other.triggers {
                    if !used.triggers.contains(&t) {
                        used.triggers.push(t);
                    }
                }
            }
        }
        for loser in &all[1..] {
            conflicts.push(Conflict {
                rule_id: id.to_string(),
                winner: best.pack.id(),
                loser: loser.pack.id(),
                kind: match loser.weaker_than(&used) {
                    true => ConflictKind::WeakeningIgnored,
                    false => ConflictKind::Overridden,
                },
            });
        }
        owners.insert(id.to_string(), best.pack.manifest().name.clone());
        snapshot.rules.insert(id.to_string(), used);
    }
    snapshot.revision = revision(&snapshot);
    (snapshot, conflicts, owners)
}

/// Merges packs: for one rule id the lower priority number wins; at equal
/// priority the strictest mode, then the higher version.
pub fn compose(packs: &[VerifiedPack]) -> (PolicySnapshot, Vec<Conflict>) {
    let (snapshot, conflicts, _) = merge(&packs.iter().collect::<Vec<_>>(), &BTreeSet::new());
    (snapshot, conflicts)
}

fn stricter_severity(
    a: mcli_contracts::Severity,
    b: mcli_contracts::Severity,
) -> mcli_contracts::Severity {
    use mcli_contracts::Severity::*;
    let rank = |s| match s {
        Low => 0,
        Medium => 1,
        High => 2,
        Critical => 3,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

fn policy(c: &Candidate) -> RulePolicy {
    let rule = c.rule;
    let files = c.pack.files();
    RulePolicy {
        evaluator: match rule.engine {
            Engine::Treesitter => "treesitter",
            Engine::Wasm => "wasm",
        }
        .to_string(),
        mode: mode(rule.default_mode),
        on_unavailable: rule.on_unavailable,
        remediation_pattern: rule.remediation_pattern.clone(),
        concepts: rule.concepts.clone(),
        severity: rule.severity,
        triggers: rule.triggers.clone(),
        priority: c.priority(),
        bypassable: rule.bypassable.unwrap_or(false),
        downgradable: rule.downgradable.unwrap_or(false),
        body: Some(Arc::new(RuleBody {
            engine: rule.engine,
            language: rule.language.clone(),
            source: files[&rule.source].clone(),
            remediation: rule
                .remediation
                .as_ref()
                .map(|p| String::from_utf8_lossy(&files[p]).into_owned()),
            reference: rule.reference.clone(),
            pack: format!("{}@{}", c.pack.manifest().name, c.pack.manifest().version),
        })),
    }
}

/// A digest of everything in the snapshot that affects a decision.
pub(crate) fn revision(snapshot: &PolicySnapshot) -> String {
    let mut hash = Sha256::new();
    let mut put = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    };
    put(snapshot.ontology_revision.as_bytes());
    for (id, r) in &snapshot.rules {
        put(id.as_bytes());
        put(r.evaluator.as_bytes());
        let mut triggers: Vec<String> = r.triggers.iter().map(|t| format!("{t:?}")).collect();
        triggers.sort_unstable();
        put(format!(
            "{:?} {:?} {:?} {} {} {} {:?} {:?} {:?}",
            r.mode,
            r.on_unavailable,
            r.severity,
            r.priority,
            r.bypassable,
            r.downgradable,
            r.remediation_pattern,
            r.concepts,
            triggers,
        )
        .as_bytes());
        if let Some(body) = &r.body {
            put(format!("{:?}", body.engine).as_bytes());
            put(format!("{:?}", body.language).as_bytes());
            put(&body.source);
            put(format!("{:?}", body.remediation).as_bytes());
        }
    }
    format!("sha256:{}", hex(&hash.finalize()))
}
