//! `telemetry/config.json`. Export is off until an endpoint is written there.
//! The environment is deliberately not read: a developer's `OTEL_*` variables
//! are meant for their own programs.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use mcli_core::{ErrorCode, McliError, McliHome};
use serde::{Deserialize, Serialize};
use ureq::http::Uri;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// `false` after `mcli telemetry off`.
    pub export: bool,
    /// An OTLP/HTTP base URL; `/v1/logs` and the like are appended.
    pub endpoint: Option<String>,
    /// A flush happens after a random time in this range.
    pub flush_secs: [u64; 2],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            export: true,
            endpoint: None,
            flush_secs: [30, 60],
        }
    }
}

pub(crate) fn dir(home: &McliHome) -> PathBuf {
    home.wal_db()
        .parent()
        .expect("the WAL is in a directory")
        .to_path_buf()
}

fn failed(why: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, format!("telemetry config: {why}"))
}

impl Config {
    pub fn to(endpoint: &str) -> Self {
        Self {
            endpoint: Some(endpoint.into()),
            ..Self::default()
        }
    }

    pub fn load(home: &McliHome) -> Result<Self, McliError> {
        let file = match fs::File::open(dir(home).join("config.json")) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(failed(e)),
        };
        let mut text = String::new();
        file.take(MAX_CONFIG_BYTES)
            .read_to_string(&mut text)
            .map_err(failed)?;
        serde_json::from_str(&text).map_err(failed)
    }

    pub fn write(home: &McliHome, config: &Self) -> Result<(), McliError> {
        let path = dir(home).join("config.json");
        let aside = path.with_extension("tmp");
        let text = serde_json::to_string_pretty(config).map_err(failed)?;
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&aside)
            .and_then(|mut f| writeln!(f, "{text}"))
            .and_then(|()| fs::rename(&aside, &path))
            .map_err(failed)
    }

    /// Where to export, if anywhere. Plain HTTP is for this machine only.
    pub fn endpoint(&self) -> Result<Option<String>, McliError> {
        let Some(endpoint) = self.endpoint.as_deref().filter(|_| self.export) else {
            return Ok(None);
        };
        let bad = || failed("the endpoint must be an https URL, or http on loopback");
        let uri: Uri = endpoint.parse().map_err(|_| bad())?;
        let authority = uri.authority().ok_or_else(bad)?;
        let loopback = is_loopback(uri.host().ok_or_else(bad)?);
        let secure = match uri.scheme_str() {
            Some("https") => true,
            Some("http") => loopback,
            _ => false,
        };
        if !secure || authority.as_str().contains('@') || uri.query().is_some() {
            return Err(bad());
        }
        Ok(Some(endpoint.trim_end_matches('/').to_string()))
    }
}

pub(crate) fn is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare == "localhost" || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}
