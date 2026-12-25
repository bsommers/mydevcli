//! The typed approved list and the digests that pin it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The largest output cap an entry can ask for.
pub(super) const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct ApprovedServer {
    /// The registry id, such as `mcp-forge/threat-model-advisor`.
    pub id: String,
    pub transport: Transport,
    /// The allow-list. A tool not named here does not exist.
    pub tools: Vec<ApprovedTool>,
    /// For one operation, connecting included.
    pub timeout: Duration,
    /// Of one call's result, as JSON.
    pub max_output_bytes: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Stdio {
        /// Absolute: nothing is looked up through `PATH` or a repository.
        command: PathBuf,
        args: Vec<String>,
        /// `sha256:<hex>` of the command file, checked at each start. On Linux
        /// the bytes checked are the bytes run.
        sha256: Option<String>,
    },
    /// Streamable HTTP: `https`, or `http` to loopback.
    Http { url: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApprovedTool {
    pub name: String,
    /// [`tool_digest`] of the description and input schema that were approved.
    pub digest: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("server id {0:?} cannot name tools")]
    Id(String),
    #[error("{0}: another server has the same tool-name prefix")]
    Duplicate(String),
    #[error("{0}: a stdio command must be an absolute path")]
    Command(String),
    #[error("{0}: the URL must be https, or http to loopback, without credentials")]
    Url(String),
}

impl ApprovedServer {
    /// The server's tool-name prefix, if the entry is safe to use. `parse_org`
    /// in `mcli-config` applies the same rules to the organisation document.
    pub(super) fn check(&self) -> Result<String, ConfigError> {
        let prefix = self.id.replace(['/', '.'], "-");
        // `__` separates server from tool, and `mcli` names are our own.
        if !is_name(&prefix)
            || prefix.contains("__")
            || prefix.starts_with('_')
            || prefix.ends_with('_')
            || prefix.to_ascii_lowercase().starts_with("mcli")
        {
            return Err(ConfigError::Id(self.id.clone()));
        }
        match &self.transport {
            Transport::Stdio { command, .. } if !command.is_absolute() => {
                Err(ConfigError::Command(self.id.clone()))
            }
            Transport::Http { url } if parse_url(url).is_none() => {
                Err(ConfigError::Url(self.id.clone()))
            }
            _ => Ok(prefix),
        }
    }
}

/// Whether assistants accept `name` in a tool name.
pub(super) fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The URL and whether it stays on this machine.
pub(super) fn parse_url(url: &str) -> Option<(reqwest::Url, bool)> {
    let url = reqwest::Url::parse(url).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']);
    let loopback = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let secure = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    let bare = url.username().is_empty() && url.password().is_none();
    (secure && bare).then_some((url, loopback))
}

/// `sha256:<hex>` of `bytes`.
pub(super) fn digest(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// The digest of a command file, as [`Transport::Stdio`] pins it.
pub fn file_digest(path: &Path) -> std::io::Result<String> {
    Ok(digest(&std::fs::read(path)?))
}

/// The digest of what a tool tells an assistant: its description and input
/// schema, independent of key order.
pub fn tool_digest(description: &str, input_schema: &Value) -> String {
    let mut canonical = String::from("[");
    write_canonical(&Value::from(description), &mut canonical);
    canonical.push(',');
    write_canonical(input_schema, &mut canonical);
    canonical.push(']');
    digest(canonical.as_bytes())
}

/// JSON with object keys sorted, whatever map `serde_json` was built with.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(&Value::from(key.as_str()), out);
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}
