//! The bundle file: `MCPACK1\n`, a length, a signature envelope, then a
//! gzip-compressed tar. Archives are read into memory and never extracted to
//! disk.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::path::Path;

use mcli_contracts::{decode, Kind, Pack, PackClass};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::prov;

const MAGIC: &[u8] = b"MCPACK1\n";
const MAX_ENVELOPE: usize = 8 * 1024;
/// Largest bundle file that is read.
pub const MAX_BUNDLE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EXPANDED: u64 = 64 * 1024 * 1024;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
pub(crate) const MANIFEST: &str = "mcli-pack.yaml";
/// The one document of a pack of class `org` (ADR 0008).
pub(crate) const ORG_CONFIG: &str = "org-config.yaml";
pub(crate) const EXTENSION: &str = "mcpack";

/// The signature over a statement naming the archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub algorithm: String,
    /// The signed statement, as the exact bytes that were signed.
    pub payload: String,
    /// Hex.
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    pub signature: Option<Signature>,
    pub archive: Vec<u8>,
}

impl Bundle {
    /// An unsigned bundle around a gzip-compressed tar.
    pub fn from_archive(archive: Vec<u8>) -> Self {
        Self {
            signature: None,
            archive,
        }
    }

    /// The content digest the lock pins. Re-signing does not change it.
    pub fn digest(&self) -> String {
        format!("sha256:{}", hex(&Sha256::digest(&self.archive)))
    }

    /// The manifest and organisation document inside, if this is a bundle of
    /// class `org`, and unverified: for a publisher's checks. Whatever enforces
    /// the document goes through [`crate::SystemOrg::verify`].
    pub fn org_config(&self) -> Result<Option<(Pack, Vec<u8>)>, String> {
        let mut files = unpack(&self.archive)?;
        let pack = manifest(&files)?;
        Ok(files.remove(ORG_CONFIG).map(|document| (pack, document)))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let envelope = self.signature.as_ref().map_or_else(Vec::new, |s| {
            serde_json::to_vec(s).expect("strings serialize")
        });
        let mut out = Vec::with_capacity(MAGIC.len() + 4 + envelope.len() + self.archive.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(envelope.len() as u32).to_be_bytes());
        out.extend_from_slice(&envelope);
        out.extend_from_slice(&self.archive);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BUNDLE_BYTES {
            return Err(format!("bundle over the {MAX_BUNDLE_BYTES} byte limit"));
        }
        let rest = bytes.strip_prefix(MAGIC).ok_or("not a pack bundle")?;
        let (len, rest) = rest.split_first_chunk::<4>().ok_or("truncated bundle")?;
        let len = u32::from_be_bytes(*len) as usize;
        if len > MAX_ENVELOPE || len > rest.len() {
            return Err("bad signature envelope length".into());
        }
        let (envelope, archive) = rest.split_at(len);
        let signature = match envelope {
            [] => None,
            bytes => Some(
                serde_json::from_slice(bytes)
                    .map_err(|e| format!("bad signature envelope: {e}"))?,
            ),
        };
        Ok(Self {
            signature,
            archive: archive.to_vec(),
        })
    }
}

/// `org/name` at `1.0.0` is `org+name@1.0.0.mcpack`.
pub fn bundle_file_name(name: &str, version: &str) -> String {
    format!("{}@{version}.{EXTENSION}", name.replace('/', "+"))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// A relative path that stays inside the pack on every platform.
fn contained(path: &str) -> bool {
    !path.contains(['\\', '\0', ':'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// The regular files of a gzip-compressed tar, within the size limits.
pub(crate) fn unpack(archive: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let bad = |e: std::io::Error| format!("unreadable archive: {e}");
    // One byte over, so that reaching it means the limit was passed.
    let stream = flate2::read::GzDecoder::new(archive).take(MAX_EXPANDED + 1);
    let mut tar = tar::Archive::new(stream);
    let over = || format!("archive expands past the {MAX_EXPANDED} byte limit");
    let mut files = BTreeMap::new();
    let mut count = 0;
    for entry in tar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        count += 1;
        if count > MAX_ENTRIES {
            return Err(format!("over the {MAX_ENTRIES} entry limit"));
        }
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(format!("entry type {kind:?} is not allowed"));
        }
        let path = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| "entry path is not UTF-8".to_string())?;
        let trimmed = match kind.is_dir() {
            true => path.strip_suffix('/').unwrap_or(&path),
            false => &path,
        };
        if !contained(trimmed) {
            return Err(format!("entry path {path:?} leaves the pack"));
        }
        if kind.is_dir() {
            continue;
        }
        if entry.size() > MAX_FILE {
            return Err(format!("{path:?} is over the {MAX_FILE} byte limit"));
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(bad)?;
        if data.len() as u64 != entry.size() {
            return Err(over());
        }
        if files.insert(path.clone(), data).is_some() {
            return Err(format!("entry path {path:?} appears twice"));
        }
    }
    let mut rest = tar.into_inner();
    std::io::copy(&mut rest, &mut std::io::sink()).map_err(bad)?;
    if rest.limit() == 0 {
        return Err(over());
    }
    Ok(files)
}

/// The manifest of unpacked files, with every file it names present.
pub(crate) fn manifest(files: &BTreeMap<String, Vec<u8>>) -> Result<Pack, String> {
    let bytes = files
        .get(MANIFEST)
        .ok_or_else(|| format!("no {MANIFEST}"))?;
    let pack: Pack = decode(Kind::Pack, bytes).map_err(|faults| {
        let faults: Vec<String> = faults.iter().map(ToString::to_string).collect();
        format!("{MANIFEST}: {}", faults.join("; "))
    })?;
    semver::Version::parse(&pack.version).map_err(|e| format!("version: {e}"))?;
    match (pack.class == PackClass::Org, files.contains_key(ORG_CONFIG)) {
        (true, false) => return Err(format!("a pack of class org needs {ORG_CONFIG}")),
        (false, true) => return Err(format!("only a pack of class org may carry {ORG_CONFIG}")),
        (true, true) => org_only(&pack, files)?,
        (false, false) => {}
    }
    for rule in &pack.rules {
        for path in std::iter::once(&rule.source).chain(rule.remediation.as_ref()) {
            if !files.contains_key(path) {
                return Err(format!("rule {}: {path} is not in the pack", rule.id));
            }
        }
        if let Some(path) = &rule.remediation {
            std::str::from_utf8(&files[path]).map_err(|_| format!("{path} is not UTF-8"))?;
        }
    }
    for pattern in &pack.patterns {
        for path in std::iter::once(&pattern.files).chain(pattern.params.as_ref()) {
            let dir = format!("{}/", path.trim_end_matches('/'));
            if !files.contains_key(path) && !files.keys().any(|f| f.starts_with(&dir)) {
                return Err(format!("pattern {}: {path} is not in the pack", pattern.id));
            }
        }
    }
    Ok(pack)
}

/// An org pack is its manifest, the document and the build graph, so nothing
/// else rides on the key that may approve programs (ADR 0008).
fn org_only(pack: &Pack, files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    for (field, set) in [
        ("mcp_bindings", !pack.mcp_bindings.is_empty()),
        ("targeting", pack.targeting.is_some()),
        ("domains", !pack.domains.is_empty()),
    ] {
        if set {
            return Err(format!("a pack of class org carries no {field}"));
        }
    }
    match files
        .keys()
        .find(|p| ![MANIFEST, ORG_CONFIG, prov::PROV].contains(&p.as_str()))
    {
        Some(extra) => Err(format!("a pack of class org may not carry {extra:?}")),
        None => Ok(()),
    }
}

#[derive(Debug)]
pub struct BuildError(pub String);

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuildError {}

/// Packs a directory into an unsigned bundle with its build provenance. The
/// same files give the same bytes. `.git` and `*.mcpack` files are left out;
/// symlinks and a `prov.jsonld` of the directory's own are refused. Build times
/// are recorded only from `SOURCE_DATE_EPOCH`.
pub fn build(dir: &Path) -> Result<(Bundle, Pack), BuildError> {
    let epoch = match std::env::var_os("SOURCE_DATE_EPOCH") {
        None => None,
        Some(v) => Some(v.to_str().and_then(|v| v.parse().ok()).ok_or_else(|| {
            BuildError(format!(
                "SOURCE_DATE_EPOCH {v:?} is not a number of seconds"
            ))
        })?),
    };
    build_at(dir, epoch)
}

/// [`build`] with the build time given, in Unix seconds, not read from the
/// environment.
pub fn build_at(dir: &Path, epoch: Option<u64>) -> Result<(Bundle, Pack), BuildError> {
    let mut files = BTreeMap::new();
    let mut total = 0;
    collect(dir, "", &mut files, &mut total).map_err(BuildError)?;
    let pack = manifest(&files).map_err(BuildError)?;
    let prov = prov::document(&pack, &files, epoch).map_err(BuildError)?;
    if files.len() >= MAX_ENTRIES || total + prov.len() as u64 + 1024 > MAX_EXPANDED {
        return Err(BuildError("pack is over the size limits".into()));
    }
    files.insert(prov::PROV.into(), prov);

    let io = |e: std::io::Error| BuildError(e.to_string());
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    for (path, data) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        tar.append_data(&mut header, path, &data[..]).map_err(io)?;
    }
    let archive = tar.into_inner().map_err(io)?.finish().map_err(io)?;
    let bundle = Bundle::from_archive(archive);
    if bundle.archive.len() > MAX_BUNDLE_BYTES - MAX_ENVELOPE - MAGIC.len() - 4 {
        return Err(BuildError(format!(
            "bundle over the {MAX_BUNDLE_BYTES} byte limit"
        )));
    }
    Ok((bundle, pack))
}

fn collect(
    dir: &Path,
    prefix: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    total: &mut u64,
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|n| format!("{n:?}: name is not UTF-8"))?;
        if name == ".git" || name.ends_with(".mcpack") {
            continue;
        }
        let path = format!("{prefix}{name}");
        if path == prov::PROV {
            return Err(format!("{path}: the build writes this file"));
        }
        let kind = entry.file_type().map_err(io)?;
        if kind.is_dir() {
            if path.split('/').count() > 16 {
                return Err(format!("{path}: nested too deeply"));
            }
            collect(&entry.path(), &format!("{path}/"), files, total)?;
            continue;
        }
        if !kind.is_file() {
            return Err(format!("{path}: only regular files and directories"));
        }
        if !contained(&path) {
            return Err(format!("{path}: not a portable path"));
        }
        let size = entry.metadata().map_err(io)?.len();
        *total += size + 1024;
        if size > MAX_FILE || *total > MAX_EXPANDED || files.len() >= MAX_ENTRIES {
            return Err(format!("{path}: pack is over the size limits"));
        }
        files.insert(path, std::fs::read(entry.path()).map_err(io)?);
    }
    Ok(())
}
