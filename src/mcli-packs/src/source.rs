//! Where bundles come from. Nothing fetched is trusted until it is verified.

use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use mcli_contracts::{parse, Kind, MAX_DOCUMENT_BYTES};
use semver::Version;
use serde_json::Value;

use crate::bundle::{bundle_file_name, Bundle, EXTENSION, MAX_BUNDLE_BYTES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRef {
    pub name: String,
    pub version: Version,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The source cannot be reached.
    Unavailable(String),
    /// The source answers and does not have the pack.
    NotFound(String),
    Invalid(String),
    Unsupported(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "source unavailable: {why}"),
            Self::NotFound(why) => write!(f, "not in the source: {why}"),
            Self::Invalid(why) => write!(f, "bad answer from the source: {why}"),
            Self::Unsupported(why) => write!(f, "unsupported source: {why}"),
        }
    }
}

impl std::error::Error for SourceError {}

pub trait PackSource {
    /// Every version on offer, ascending. These are claims until verified.
    fn versions(&self, name: &str) -> Result<Vec<Version>, SourceError>;
    fn fetch(&self, r: &PackRef) -> Result<Bundle, SourceError>;
}

/// A directory, an `https://` registry, or (for tests and local proxies) an
/// `http://` registry on loopback. `oci://` is not implemented.
pub fn open_source(location: &str) -> Result<Box<dyn PackSource>, SourceError> {
    if location.starts_with("https://") || loopback_http(location) {
        return Ok(Box::new(Registry::new(location)));
    }
    if location.contains("://") {
        return Err(SourceError::Unsupported(format!(
            "{location}: use a directory or an https:// registry"
        )));
    }
    Ok(Box::new(Directory(PathBuf::from(location))))
}

fn loopback_http(location: &str) -> bool {
    let Some(rest) = location.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    ["127.0.0.1", "[::1]"].iter().any(|host| {
        authority.strip_prefix(host).is_some_and(|port| {
            port.is_empty()
                || port
                    .strip_prefix(':')
                    .is_some_and(|p| p.parse::<u16>().is_ok())
        })
    })
}

struct Directory(PathBuf);

impl Directory {
    fn unavailable(&self, e: impl fmt::Display) -> SourceError {
        SourceError::Unavailable(format!("{}: {e}", self.0.display()))
    }
}

impl PackSource for Directory {
    fn versions(&self, name: &str) -> Result<Vec<Version>, SourceError> {
        let file = bundle_file_name(name, "");
        let prefix = file.trim_end_matches(&format!(".{EXTENSION}"));
        let suffix = format!(".{EXTENSION}");
        let mut versions = Vec::new();
        for entry in std::fs::read_dir(&self.0).map_err(|e| self.unavailable(e))? {
            let entry = entry.map_err(|e| self.unavailable(e))?;
            let file = entry.file_name();
            let version = file
                .to_str()
                .and_then(|f| f.strip_prefix(prefix)?.strip_suffix(&suffix))
                .and_then(|v| Version::parse(v).ok());
            versions.extend(version);
        }
        versions.sort();
        Ok(versions)
    }

    fn fetch(&self, r: &PackRef) -> Result<Bundle, SourceError> {
        use std::io::Read;
        let path = self
            .0
            .join(bundle_file_name(&r.name, &r.version.to_string()));
        let missing = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::NotFound => SourceError::NotFound(path.display().to_string()),
            _ => self.unavailable(e),
        };
        // A FIFO would block the open, so look first.
        if !std::fs::metadata(&path).map_err(missing)?.is_file() {
            return Err(SourceError::Invalid(format!(
                "{}: not a regular file",
                path.display()
            )));
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(missing)?
            .take(MAX_BUNDLE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(missing)?;
        Bundle::from_bytes(&bytes).map_err(SourceError::Invalid)
    }
}

/// IF-02: `/v1/index` and `/v1/blobs/{digest}`. The index is not trusted; the
/// pack signature is what counts.
struct Registry {
    base: String,
    agent: ureq::Agent,
    index: OnceLock<Value>,
}

impl Registry {
    fn new(base: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .max_redirects(0)
            .build();
        Self {
            base: base.trim_end_matches('/').to_string(),
            agent: config.into(),
            index: OnceLock::new(),
        }
    }

    fn get(&self, path: &str, limit: usize) -> Result<Vec<u8>, SourceError> {
        let url = format!("{}{path}", self.base);
        let failed = |e: ureq::Error| match e {
            ureq::Error::StatusCode(404) => SourceError::NotFound(url.clone()),
            ureq::Error::BodyExceedsLimit(_) => {
                SourceError::Invalid(format!("{url}: over {limit} bytes"))
            }
            e => SourceError::Unavailable(format!("{url}: {e}")),
        };
        let mut response = self.agent.get(&url).call().map_err(failed)?;
        if response.status() != 200 {
            return Err(SourceError::Unavailable(format!(
                "{url}: status {}",
                response.status()
            )));
        }
        response
            .body_mut()
            .with_config()
            .limit(limit as u64)
            .read_to_vec()
            .map_err(failed)
    }

    /// `(version, digest)` of every release of a pack.
    fn releases(&self, name: &str) -> Result<Vec<(Version, String)>, SourceError> {
        let index = match self.index.get() {
            Some(index) => index,
            None => {
                let bytes = self.get("/v1/index", MAX_DOCUMENT_BYTES)?;
                let index = parse(Kind::RegistryIndex, &bytes).map_err(|faults| {
                    SourceError::Invalid(format!("{}: index: {}", self.base, faults[0]))
                })?;
                self.index.get_or_init(|| index)
            }
        };
        Ok(index["packs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["name"] == name)
            .filter_map(|p| {
                let version = Version::parse(p["version"].as_str()?).ok()?;
                Some((version, p["digest"].as_str()?.to_string()))
            })
            .collect())
    }
}

impl PackSource for Registry {
    fn versions(&self, name: &str) -> Result<Vec<Version>, SourceError> {
        let mut versions: Vec<Version> = self.releases(name)?.into_iter().map(|(v, _)| v).collect();
        versions.sort();
        Ok(versions)
    }

    fn fetch(&self, r: &PackRef) -> Result<Bundle, SourceError> {
        let (_, digest) = self
            .releases(&r.name)?
            .into_iter()
            .find(|(v, _)| *v == r.version)
            .ok_or_else(|| SourceError::NotFound(format!("{}@{}", r.name, r.version)))?;
        let bytes = self.get(&format!("/v1/blobs/{digest}"), MAX_BUNDLE_BYTES)?;
        let bundle = Bundle::from_bytes(&bytes).map_err(SourceError::Invalid)?;
        if bundle.digest() != digest {
            return Err(SourceError::Invalid(format!(
                "{}@{}: content does not match the index digest",
                r.name, r.version
            )));
        }
        Ok(bundle)
    }
}
