//! Reading untrusted files: regular files only; size, depth and count limits.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use mcli_core::{ErrorCode, McliError};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{check, Adapter, Loaded, OntologySource};

pub const MAX_BYTES: usize = mcli_contracts::MAX_DOCUMENT_BYTES;
pub const MAX_CONCEPTS: usize = 10_000;
pub const MAX_RELATIONS: usize = 40_000;

pub(crate) fn invalid(path: &Path, why: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Environment, format!("{}: {why}", path.display()))
}

/// The bytes of a regular file of at most [`MAX_BYTES`].
pub(crate) fn bytes(path: &Path) -> Result<Vec<u8>, McliError> {
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display()));
    // Checked before opening: opening a FIFO would wait for a writer.
    if !std::fs::metadata(path).map_err(io)?.is_file() {
        return Err(invalid(path, "not a regular file"));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(io)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid(path, format!("over the {MAX_BYTES} byte limit")));
    }
    Ok(bytes)
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// JSON nested at most [`mcli_contracts::MAX_DEPTH`] deep; `serde_json` stops
/// at its own recursion limit, which is checked for here to name the cause.
pub(crate) fn json(bytes: &[u8]) -> Result<Value, String> {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for &b in bytes {
        match b {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'{' | b'[' if !quoted => {
                depth += 1;
                if depth > mcli_contracts::MAX_DEPTH {
                    return Err(format!(
                        "over the depth limit of {}",
                        mcli_contracts::MAX_DEPTH
                    ));
                }
            }
            b'}' | b']' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))
}

pub(crate) struct FileSource {
    path: PathBuf,
    adapter: &'static dyn Adapter,
}

impl FileSource {
    pub(crate) fn new(path: &Path, adapter: &'static dyn Adapter) -> Self {
        Self {
            path: path.to_path_buf(),
            adapter,
        }
    }
}

impl OntologySource for FileSource {
    fn load(&self) -> Result<Loaded, McliError> {
        let bytes = bytes(&self.path)?;
        let (graph, version) = json(&bytes)
            .and_then(|document| self.adapter.import(document))
            .and_then(|(graph, version)| check::check(&graph).map(|()| (graph, version)))
            .map_err(|why| invalid(&self.path, why))?;
        Ok(Loaded {
            graph,
            version,
            sha256: sha256(&bytes),
        })
    }
}
