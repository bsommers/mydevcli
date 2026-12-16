//! `mcli-sources.yaml`: which packs to fetch and which keys to trust. User or
//! org configuration only; never read from a repository being checked.

use std::fmt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use mcli_contracts::{read_limited, Pin};
use serde::{Deserialize, Serialize};

use crate::sign::public_key_bytes;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpec {
    pub name: String,
    /// A directory, `https://` registry or `oci://` reference.
    pub source: String,
    /// A semver requirement such as `^1.2`.
    pub constraint: String,
    pub pin: Pin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustEntry {
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// What the key may sign. `org` is granted only by the system file.
    #[serde(default = "packs_only")]
    pub roles: Vec<Role>,
}

fn packs_only() -> Vec<Role> {
    vec![Role::Packs]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Rule, pattern and domain packs.
    Packs,
    /// The organisation document (ADR 0008).
    Org,
}

/// A trust entry that verifies nothing, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedTrust {
    pub identity: String,
    /// `org-role`, `unsupported` or `no-role`.
    pub kind: &'static str,
    pub reason: String,
}

impl TrustEntry {
    /// The public key, when the entry has a readable one and no issuer.
    pub(crate) fn public_key(&self) -> Option<Vec<u8>> {
        match (&self.issuer, &self.key) {
            (None, Some(key)) => public_key_bytes(key),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrustRoot {
    pub entries: Vec<TrustEntry>,
}

/// Trust from user or org configuration. It verifies packs and never the
/// organisation document: that trust is [`crate::SystemOrg`]'s alone.
impl TrustRoot {
    /// Entries that can verify a pack. One that claims `org` is refused whole.
    pub(crate) fn usable(&self) -> impl Iterator<Item = (&str, Vec<u8>)> {
        self.entries
            .iter()
            .filter(|e| e.roles.contains(&Role::Packs) && !e.roles.contains(&Role::Org))
            .filter_map(|e| Some((e.identity.as_str(), e.public_key()?)))
    }

    /// Entries that never verify anything, to be reported (G6).
    pub fn rejected(&self) -> Vec<RejectedTrust> {
        self.entries
            .iter()
            .filter_map(|e| {
                let (kind, reason) = if e.roles.contains(&Role::Org) {
                    let why = format!("only {} may grant the `org` role", crate::SYSTEM_FILE);
                    ("org-role", why)
                } else if e.public_key().is_none() {
                    ("unsupported", "an issuer, or no readable key".into())
                } else if e.roles.is_empty() {
                    ("no-role", "no role is listed".into())
                } else {
                    return None;
                };
                Some(RejectedTrust {
                    identity: e.identity.clone(),
                    kind,
                    reason,
                })
            })
            .collect()
    }

    /// Identities of entries with an issuer or a bad key.
    pub fn unsupported(&self) -> Vec<String> {
        self.rejected()
            .into_iter()
            .filter(|r| r.kind == "unsupported")
            .map(|r| r.identity)
            .collect()
    }

    /// `trust:<identity>:<kind>` for every rejected entry.
    pub(crate) fn degraded(&self) -> Vec<String> {
        self.rejected()
            .iter()
            .map(|r| format!("trust:{}:{}", r.identity, r.kind))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesConfig {
    #[serde(default)]
    pub packs: Vec<SourceSpec>,
    #[serde(default)]
    pub trust: Vec<TrustEntry>,
}

#[derive(Debug)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl SourcesConfig {
    pub fn trust_root(&self) -> TrustRoot {
        TrustRoot {
            entries: self.trust.clone(),
        }
    }

    /// Reads a file owned by the user or root that others cannot write.
    /// Relative directory sources are resolved against its directory.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let fail = |why: String| ConfigError(format!("{}: {why}", path.display()));
        let path = std::path::absolute(path).map_err(|e| fail(e.to_string()))?;
        let meta = std::fs::metadata(&path).map_err(|e| fail(e.to_string()))?;
        let me = rustix::process::geteuid().as_raw();
        if meta.mode() & 0o022 != 0 || (meta.uid() != me && meta.uid() != 0) {
            return Err(fail(
                "must be owned by you or root and not writable by others".into(),
            ));
        }
        let bytes = read_limited(&path).map_err(|e| ConfigError(e.message))?;
        let mut config: Self = serde_norway::from_slice(&bytes).map_err(|e| fail(e.to_string()))?;
        config.check().map_err(|e| fail(e.0))?;
        for spec in &mut config.packs {
            if !spec.source.contains("://") {
                let joined = path.parent().unwrap_or(Path::new("/")).join(&spec.source);
                spec.source = joined.display().to_string();
            }
        }
        Ok(config)
    }

    pub(crate) fn check(&self) -> Result<(), ConfigError> {
        let mut names = std::collections::BTreeSet::new();
        for spec in &self.packs {
            if !names.insert(&spec.name) {
                return Err(ConfigError(format!("pack {} is listed twice", spec.name)));
            }
            semver::VersionReq::parse(&spec.constraint)
                .map_err(|e| ConfigError(format!("pack {}: constraint: {e}", spec.name)))?;
        }
        Ok(())
    }
}
