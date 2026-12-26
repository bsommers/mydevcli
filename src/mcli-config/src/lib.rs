//! One validated configuration model (plan 08). `merge` is pure; [`file`] reads and
//! writes the documents.
//!
//! The base is the snapshot made from the verified packs and built-in checks.
//! `Org` documents are signed policy and may set any value; `Repo` and `Local`
//! documents can only make a rule stricter (G3).

pub mod file;
mod org;

pub use org::{parse_org, OrgDocument, MAX_ORG_BYTES};

use std::collections::BTreeMap;
use std::fmt;

use mcli_contracts::{OnUnavailable, RequiredPack};
use mcli_core::Mode;
use mcli_domain::policy::{PolicySnapshot, RulePolicy};
use serde::de::{Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

/// Applied in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    Builtin,
    Org,
    Repo,
    Local,
}

// Unlike the contract enums, an unknown value here is an error, not a default.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeValue {
    Off,
    Shadow,
    Warn,
    Enforce,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackValue {
    Skip,
    Warn,
    UseCached,
    FailClosed,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleOverride {
    pub mode: Option<ModeValue>,
    pub on_unavailable: Option<FallbackValue>,
    pub bypassable: Option<bool>,
    pub downgradable: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigDoc {
    /// Domain tags of a workspace.
    pub tags: Vec<String>,
    pub rules: BTreeMap<String, RuleOverride>,
    /// `lineage.retention_days`: the local layer only. 0 keeps records for ever.
    pub lineage_retention_days: Option<u32>,
    /// Set by [`parse_org`] only; see [`required_packs`].
    pub require_packs: Vec<RequiredPack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejection {
    pub layer: Layer,
    pub key: String,
    pub reason: String,
}

/// One layer as read.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub layer: Layer,
    pub doc: ConfigDoc,
    /// Keys this layer may not set. The rest of the document still applies.
    pub refused: Vec<Rejection>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    pub snapshot: PolicySnapshot,
    /// Which layer set each changed `rules.<id>.<field>`.
    pub set_by: BTreeMap<String, Layer>,
    pub rejected: Vec<Rejection>,
}

/// Entries of `tags` and `rules`, and the length of each name.
const MAX_ENTRIES: usize = 256;
const MAX_NAME: usize = 256;

// Read straight into bounded types, never through a tree of values: YAML aliases
// would let a small file in a repository expand without limit.
struct Top {
    doc: ConfigDoc,
    unknown: Vec<String>,
}

impl<'de> Deserialize<'de> for Top {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(TopVisitor)
    }
}

struct TopVisitor;

impl<'de> Visitor<'de> for TopVisitor {
    type Value = Top;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a mapping")
    }

    fn visit_unit<E: Error>(self) -> Result<Top, E> {
        Ok(Top {
            doc: ConfigDoc::default(),
            unknown: Vec::new(),
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Top, A::Error> {
        let mut top = self.visit_unit::<A::Error>()?;
        while let Some(Name(key)) = map.next_key()? {
            match key.as_str() {
                "tags" => top.doc.tags = map.next_value::<Tags>()?.0,
                "rules" => top.doc.rules = map.next_value::<Rules>()?.0,
                "lineage" => top.doc.lineage_retention_days = map.next_value::<Lineage>()?.0,
                _ => {
                    // Skipped without following any alias in it.
                    map.next_value::<IgnoredAny>()?;
                    if top.unknown.len() == MAX_ENTRIES {
                        return Err(Error::custom("too many settings"));
                    }
                    top.unknown.push(key);
                }
            }
        }
        Ok(top)
    }
}

struct Name(String);

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let name = String::deserialize(de)?;
        match name.len() <= MAX_NAME {
            true => Ok(Self(name)),
            false => Err(Error::custom("a name is too long")),
        }
    }
}

struct Tags(Vec<String>);

impl<'de> Deserialize<'de> for Tags {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Tags;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list of tags")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tags, A::Error> {
                let mut tags = Vec::new();
                while let Some(Name(tag)) = seq.next_element()? {
                    if tags.len() == MAX_ENTRIES {
                        return Err(Error::custom("too many tags"));
                    }
                    tags.push(tag);
                }
                Ok(Tags(tags))
            }
        }
        de.deserialize_seq(V)
    }
}

/// `lineage: {retention_days: N}`; nothing else is a lineage setting.
struct Lineage(Option<u32>);

impl<'de> Deserialize<'de> for Lineage {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Lineage;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a mapping with retention_days")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Lineage, A::Error> {
                let mut days = None;
                while let Some(Name(key)) = map.next_key()? {
                    match key.as_str() {
                        "retention_days" => days = Some(map.next_value::<u32>()?),
                        _ => return Err(Error::custom(format!("unknown lineage setting {key}"))),
                    }
                }
                Ok(Lineage(days))
            }
        }
        de.deserialize_map(V)
    }
}

struct Rules(BTreeMap<String, RuleOverride>);

impl<'de> Deserialize<'de> for Rules {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Rules;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a mapping of rules")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Rules, A::Error> {
                let mut rules = BTreeMap::new();
                let mut seen = 0;
                while let Some(Name(id)) = map.next_key()? {
                    seen += 1;
                    if seen > MAX_ENTRIES {
                        return Err(Error::custom("too many rules"));
                    }
                    rules.insert(id, map.next_value()?);
                }
                Ok(Rules(rules))
            }
        }
        de.deserialize_map(V)
    }
}

/// Reads one YAML or JSON document. `Err` means the whole document is unusable,
/// so the caller keeps what it had.
pub fn parse(layer: Layer, bytes: &[u8]) -> Result<Parsed, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let blank = |l: &str| l.trim().is_empty() || l.trim_start().starts_with('#');
    let Top { doc, mut unknown } = match text.lines().all(blank) {
        true => Top {
            doc: ConfigDoc::default(),
            unknown: Vec::new(),
        },
        false => serde_norway::from_str(text).map_err(|e| e.to_string())?,
    };
    let mut doc = doc;
    // Only the person whose records they are decides how long they are kept.
    if layer != Layer::Local && doc.lineage_retention_days.take().is_some() {
        unknown.push("lineage".into());
    }
    unknown.sort();
    let refused = unknown
        .into_iter()
        .map(|key| Rejection {
            layer,
            reason: "not a setting this layer can change".into(),
            key,
        })
        .collect();
    Ok(Parsed {
        layer,
        doc,
        refused,
    })
}

pub fn merge(base: &PolicySnapshot, layers: &[Parsed]) -> Effective {
    let mut layers: Vec<&Parsed> = layers.iter().collect();
    layers.sort_by_key(|p| p.layer);
    let mut out = Effective {
        snapshot: base.clone(),
        set_by: BTreeMap::new(),
        rejected: Vec::new(),
    };
    for parsed in layers {
        out.rejected.extend(parsed.refused.iter().cloned());
        for (id, wanted) in &parsed.doc.rules {
            match out.snapshot.rules.get_mut(id) {
                Some(rule) => apply(
                    parsed.layer,
                    id,
                    rule,
                    wanted,
                    &mut out.set_by,
                    &mut out.rejected,
                ),
                None => out.rejected.push(Rejection {
                    layer: parsed.layer,
                    key: format!("rules.{id}"),
                    reason: "no such rule is installed".into(),
                }),
            }
        }
    }
    if out.snapshot != *base {
        out.snapshot.revision = revision(&base.revision, &out);
    }
    out
}

/// The packs signed policy requires. Only the `Org` layer can name them, so no
/// repository file, local file or workspace detection can remove one (G3).
pub fn required_packs(layers: &[Parsed]) -> Vec<RequiredPack> {
    layers
        .iter()
        .filter(|p| p.layer == Layer::Org)
        .flat_map(|p| p.doc.require_packs.iter().cloned())
        .collect()
}

fn mode(mode: ModeValue) -> Mode {
    match mode {
        ModeValue::Off => Mode::Off,
        ModeValue::Shadow => Mode::Shadow,
        ModeValue::Warn => Mode::Warn,
        ModeValue::Enforce => Mode::Enforce,
    }
}

fn fallback(value: FallbackValue) -> OnUnavailable {
    match value {
        FallbackValue::Skip => OnUnavailable::Skip,
        FallbackValue::Warn => OnUnavailable::Warn,
        FallbackValue::UseCached => OnUnavailable::UseCached,
        FallbackValue::FailClosed => OnUnavailable::FailClosed,
    }
}

fn rank(on: OnUnavailable) -> u8 {
    match on {
        OnUnavailable::Skip => 0,
        OnUnavailable::Warn => 1,
        OnUnavailable::UseCached => 2,
        OnUnavailable::FailClosed => 3,
    }
}

fn apply(
    layer: Layer,
    id: &str,
    rule: &mut RulePolicy,
    wanted: &RuleOverride,
    set_by: &mut BTreeMap<String, Layer>,
    rejected: &mut Vec<Rejection>,
) {
    let org = layer <= Layer::Org;
    let mut field = |name: &str, changes: bool, stricter: bool| {
        if !changes {
            return false;
        }
        let key = format!("rules.{id}.{name}");
        if org || stricter {
            set_by.insert(key, layer);
            return true;
        }
        rejected.push(Rejection {
            layer,
            key,
            reason: "would loosen the rule; only signed policy can".into(),
        });
        false
    };
    if let Some(want) = wanted.mode.map(mode) {
        if field("mode", want != rule.mode, want > rule.mode) {
            rule.mode = want;
        }
    }
    if let Some(want) = wanted.on_unavailable.map(fallback) {
        let have = rule.on_unavailable;
        if field("on_unavailable", want != have, rank(want) > rank(have)) {
            rule.on_unavailable = want;
        }
    }
    if let Some(want) = wanted.bypassable {
        if field("bypassable", want != rule.bypassable, !want) {
            rule.bypassable = want;
        }
    }
    if let Some(want) = wanted.downgradable {
        if field("downgradable", want != rule.downgradable, !want) {
            rule.downgradable = want;
        }
    }
}

/// Names the base and every change made to it, so equal results share a name (G7).
fn revision(base: &str, out: &Effective) -> String {
    let mut hash = Sha256::new();
    let mut put = |text: &str| {
        hash.update((text.len() as u64).to_be_bytes());
        hash.update(text.as_bytes());
    };
    put(base);
    for key in out.set_by.keys() {
        put(key);
        let rule = key
            .strip_prefix("rules.")
            .and_then(|k| k.rsplit_once('.'))
            .and_then(|(id, _)| out.snapshot.rules.get(id));
        if let Some(r) = rule {
            put(&format!(
                "{:?} {:?} {} {}",
                r.mode, r.on_unavailable, r.bypassable, r.downgradable
            ));
        }
    }
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// The snapshot with every bypassable rule only recording, and which rules those
/// are. For git hooks run with `MCLI_BYPASS_REASON`.
pub fn bypass(base: &PolicySnapshot) -> (PolicySnapshot, Vec<String>) {
    let mut out = Effective {
        snapshot: base.clone(),
        set_by: BTreeMap::new(),
        rejected: Vec::new(),
    };
    let mut bypassed = Vec::new();
    for (id, rule) in &mut out.snapshot.rules {
        if rule.bypassable && rule.mode > Mode::Shadow {
            rule.mode = Mode::Shadow;
            bypassed.push(id.clone());
            out.set_by.insert(format!("rules.{id}.mode"), Layer::Local);
        }
    }
    if !bypassed.is_empty() {
        out.snapshot.revision = revision(&base.revision, &out);
    }
    (out.snapshot, bypassed)
}
