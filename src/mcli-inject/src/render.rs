//! Parameters and `{{name}}` substitution.

use std::collections::BTreeMap;

use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{invalid, InjectError};

const MAX_PARAMS: usize = 64;
const MAX_VALUE: usize = 4096;
const MAX_PARAMS_FILE: usize = 64 * 1024;
const MAX_REGEX: usize = 512;
/// For a parameter that declares no pattern of its own.
const PLAIN: &str = "[A-Za-z0-9_.-]{1,64}";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamSpec {
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// A regular expression the whole value must match; without one, only
    /// `[A-Za-z0-9_.-]{1,64}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn name_byte(b: u8) -> bool {
    name_start(b) || b.is_ascii_digit()
}

fn whole(pattern: &str) -> Option<regex::Regex> {
    (pattern.len() <= MAX_REGEX)
        .then(|| {
            RegexBuilder::new(&format!("^(?:{pattern})$"))
                .size_limit(1 << 20)
                .build()
                .ok()
        })
        .flatten()
}

/// The params file of a pattern.
pub(crate) fn specs(bytes: &[u8]) -> Result<BTreeMap<String, ParamSpec>, InjectError> {
    let bad = |why: &str| invalid(format!("the pattern's params file {why}"));
    if bytes.len() > MAX_PARAMS_FILE {
        return Err(bad("is too large"));
    }
    let specs: BTreeMap<String, ParamSpec> =
        serde_json::from_slice(bytes).map_err(|_| bad("is not the expected JSON"))?;
    let name = |n: &String| {
        n.len() <= 64 && n.bytes().next().is_some_and(name_start) && n.bytes().all(name_byte)
    };
    let pattern = |s: &ParamSpec| s.pattern.as_deref().is_none_or(|p| whole(p).is_some());
    if specs.len() > MAX_PARAMS || !specs.keys().all(name) || !specs.values().all(pattern) {
        return Err(bad("has too many parameters, a bad name or a bad pattern"));
    }
    Ok(specs)
}

/// The value of every declared parameter.
pub(crate) fn values(
    specs: &BTreeMap<String, ParamSpec>,
    given: &Map<String, Value>,
) -> Result<BTreeMap<String, String>, InjectError> {
    if let Some(name) = given.keys().find(|n| !specs.contains_key(*n)) {
        return Err(invalid(format!("unknown parameter {name:?}")));
    }
    let mut values = BTreeMap::new();
    for (name, spec) in specs {
        let value = match given.get(name) {
            Some(Value::String(v)) => Some(v),
            Some(_) => return Err(invalid(format!("parameter {name} must be a string"))),
            None if spec.required && spec.default.is_none() => {
                return Err(invalid(format!("parameter {name} is required")))
            }
            None => spec.default.as_ref(),
        };
        if let Some(value) = value {
            if value.len() > MAX_VALUE || value.contains('\0') {
                return Err(invalid(format!(
                    "parameter {name} is too long or holds NUL"
                )));
            }
            let matches = |p: &str| whole(p).is_some_and(|r| r.is_match(value));
            if !matches(spec.pattern.as_deref().unwrap_or(PLAIN)) {
                return Err(invalid(format!(
                    "parameter {name} does not match its pattern"
                )));
            }
        }
        values.insert(name.clone(), value.cloned().unwrap_or_default());
    }
    Ok(values)
}

/// One pass: what a value holds is never looked at again. `None` past `limit`.
pub(crate) fn render(
    template: &[u8],
    values: &BTreeMap<String, String>,
    limit: usize,
) -> Result<Option<Vec<u8>>, InjectError> {
    let mut out = Vec::with_capacity(template.len().min(limit));
    let mut rest = template;
    while !rest.is_empty() {
        let placeholder = rest.strip_prefix(b"{{").and_then(|r| {
            let len = r.iter().take_while(|b| name_byte(**b)).count();
            let (name, after) = r.split_at(len);
            let after = after.strip_prefix(b"}}")?;
            name.first()
                .is_some_and(|b| name_start(*b))
                .then_some((name, after))
        });
        let (bytes, after) = match placeholder {
            Some((name, after)) => {
                // ASCII, as checked above.
                let name = String::from_utf8_lossy(name);
                let value = values.get(name.as_ref()).ok_or_else(|| {
                    invalid(format!("the pattern uses undeclared parameter {name}"))
                })?;
                (value.as_bytes(), after)
            }
            None => (&rest[..1], &rest[1..]),
        };
        if out.len() + bytes.len() > limit {
            return Ok(None);
        }
        out.extend_from_slice(bytes);
        rest = after;
    }
    Ok(Some(out))
}
