//! The system file that anchors organisation trust (ADR 0008). The assistant
//! runs as the user, so nothing the user can write is believed here: the file
//! and every directory above it must be root's and writable by no one else.
//! There is no environment variable or option that moves it.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{openat, Mode, OFlags, CWD};
use rustix::io::Errno;
use semver::Version;
use serde::Deserialize;

use crate::config::{RejectedTrust, Role, TrustEntry};
use crate::source::open_source;

/// The one place organisation trust is read from.
pub const SYSTEM_FILE: &str = "/etc/mcli/org.yaml";

const MAX_BYTES: u64 = 64 * 1024;
const MAX_KEYS: usize = 16;

/// Who a user id is in the initial user namespace, and nowhere else.
const UID_MAP: &str = "/proc/self/uid_map";

/// User namespaces, where a user can mount a file of their own over root's,
/// are a Linux feature. Elsewhere there is nothing to check, and no map to read.
const USER_NAMESPACES: bool = cfg!(target_os = "linux");

/// The system file is there and cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemError {
    pub path: PathBuf,
    pub reason: String,
}

impl fmt::Display for SystemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.reason)
    }
}

impl std::error::Error for SystemError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    bundle: BundleSpec,
    trust: Vec<TrustEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleSpec {
    name: String,
    source: String,
    #[serde(default)]
    min_version: Option<String>,
    required: bool,
}

pub(crate) struct Key {
    pub(crate) identity: String,
    pub(crate) public: Vec<u8>,
    pub(crate) org: bool,
    /// Vouches for the packs the document requires.
    pub(crate) packs: bool,
}

/// What the system file says. Only loading that file makes one, so holding it
/// is what gives a key the `org` role.
pub struct SystemOrg {
    name: String,
    source: String,
    min_version: Option<Version>,
    required: bool,
    pub(crate) keys: Vec<Key>,
    rejected: Vec<RejectedTrust>,
}

impl fmt::Debug for SystemOrg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemOrg")
            .field("name", &self.name)
            .field("source", &self.source)
            .field("min_version", &self.min_version)
            .field("required", &self.required)
            .finish_non_exhaustive()
    }
}

impl SystemOrg {
    /// Reads [`SYSTEM_FILE`]. `None` when there is none: no organisation layer.
    /// A file that is there is refused inside a user namespace, where anyone
    /// can mount a file of their own over it that looks like root's. Only Linux
    /// has them, so the check is made only there.
    pub fn load() -> Result<Option<Self>, SystemError> {
        let file = Path::new(SYSTEM_FILE);
        // macOS keeps `/etc` as a link to `/private/etc`. Links are never
        // followed, so the real directory is where the walk starts.
        let anchor = Path::new(if cfg!(target_os = "macos") {
            "/private"
        } else {
            "/"
        });
        let below = file.strip_prefix("/").expect("an absolute path");
        let found = Self::read(anchor, below, 0);
        let map = std::fs::read_to_string(UID_MAP).ok();
        if matches!(found, Ok(None)) || !USER_NAMESPACES || initial_user_namespace(map.as_deref()) {
            return found;
        }
        Err(SystemError {
            path: file.into(),
            reason: format!(
                "not believed inside a user namespace, or where {UID_MAP} cannot be read"
            ),
        })
    }

    /// For tests: reads `file` below `anchor`, both owned by `owner`, without
    /// looking above `anchor`. A program must use [`SystemOrg::load`].
    #[doc(hidden)]
    pub fn load_from(anchor: &Path, file: &Path, owner: u32) -> Result<Option<Self>, SystemError> {
        Self::read(anchor, file, owner)
    }

    fn read(anchor: &Path, file: &Path, owner: u32) -> Result<Option<Self>, SystemError> {
        let fail = |reason: String| SystemError {
            path: anchor.join(file),
            reason,
        };
        let Some(bytes) = protected_read(anchor, file, owner).map_err(fail)? else {
            return Ok(None);
        };
        Self::parse(&bytes).map(Some).map_err(fail)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        if may_hold_alias(text) {
            return Err("YAML anchors and aliases are not allowed".into());
        }
        // The parser's message quotes the file, which `mcli org trust` may have
        // been pointed at as root.
        let doc: Document = serde_norway::from_str(text).map_err(|e| match e.location() {
            Some(at) => format!(
                "not a system file (line {}, column {})",
                at.line(),
                at.column()
            ),
            None => "not a system file".to_string(),
        })?;
        let BundleSpec {
            name,
            source,
            min_version,
            required,
        } = doc.bundle;
        if !valid_name(&name) {
            return Err("the bundle name is not a pack name".into());
        }
        if !source.contains("://") && !Path::new(&source).is_absolute() {
            return Err("bundle source must be an absolute directory or a URL".into());
        }
        open_source(&source).map_err(|e| format!("bundle source: {e}"))?;
        let min_version = min_version
            .map(|v| Version::parse(&v).map_err(|e| format!("min_version: {e}")))
            .transpose()?;
        if doc.trust.len() > MAX_KEYS {
            return Err(format!("over {MAX_KEYS} trust entries"));
        }
        let mut keys = Vec::new();
        let mut rejected = Vec::new();
        for entry in doc.trust {
            let org = entry.roles.contains(&Role::Org);
            let packs = entry.roles.contains(&Role::Packs);
            let public = entry.public_key();
            if public.is_none() || !(org || packs) {
                let (kind, reason) = match public {
                    None => ("unsupported", "an issuer, or no readable key"),
                    Some(_) => ("no-role", "no role is listed"),
                };
                rejected.push(RejectedTrust {
                    identity: entry.identity.clone(),
                    kind,
                    reason: reason.into(),
                });
            }
            if let Some(public) = public {
                keys.push(Key {
                    identity: entry.identity,
                    public,
                    org,
                    packs,
                });
            }
        }
        if !keys.iter().any(|k| k.org) {
            return Err("no usable key with the `org` role".into());
        }
        Ok(Self {
            name,
            source,
            min_version,
            required,
            keys,
            rejected,
        })
    }

    /// The organisation bundle's pack name.
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn min_version(&self) -> Option<&Version> {
        self.min_version.as_ref()
    }
    /// Whether going without a verified bundle is a fault.
    pub fn required(&self) -> bool {
        self.required
    }
    /// Entries of the file that verify nothing.
    pub fn rejected(&self) -> &[RejectedTrust] {
        &self.rejected
    }
}

/// Whether the map is the identity over every id, as only the initial user
/// namespace, or one root set up to equal it, has.
fn initial_user_namespace(uid_map: Option<&str>) -> bool {
    uid_map.is_some_and(|map| map.split_whitespace().eq(["0", "0", "4294967295"]))
}

/// Reads the file through handles, so what is checked is what is read. Each
/// component is opened from its parent without following links. `None` when a
/// component does not exist.
fn protected_read(anchor: &Path, file: &Path, owner: u32) -> Result<Option<Vec<u8>>, String> {
    let names: Vec<_> = file
        .components()
        .map(|c| match c {
            Component::Normal(name) => Ok(name),
            _ => Err("not a plain path".to_string()),
        })
        .collect::<Result<_, _>>()?;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut at = anchor.to_path_buf();
    let mut handle = match openat(CWD, anchor, flags | OFlags::DIRECTORY, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", at.display())),
    };
    // Kept until the file is known to exist: with no file there is no fault.
    let mut unsafe_parent = protected(&handle, &at, owner).err();
    for (i, name) in names.iter().enumerate() {
        at.push(name);
        let directory = match i + 1 < names.len() {
            true => OFlags::DIRECTORY,
            false => OFlags::empty(),
        };
        handle = match openat(&handle, *name, flags | directory, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(format!("{}: {e} (links are not followed)", at.display())),
        };
        if i + 1 < names.len() {
            unsafe_parent = unsafe_parent.or(protected(&handle, &at, owner).err());
        }
    }
    if let Some(why) = unsafe_parent {
        return Err(why);
    }
    protected(&handle, &at, owner)?;
    if !handle.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("not a regular file".into());
    }
    let mut bytes = Vec::new();
    handle
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("over the {MAX_BYTES} byte limit"));
    }
    Ok(Some(bytes))
}

fn protected(handle: &File, path: &Path, owner: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let meta = handle
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.uid() != owner || meta.mode() & 0o022 != 0 {
        return Err(format!(
            "{}: must be owned by uid {owner} and not writable by group or other",
            path.display()
        ));
    }
    Ok(())
}

/// Whether a `&` or `*` stands where an anchor or alias could start. Errs towards
/// yes: inside a quoted string it is refused too. Comment lines are skipped.
fn may_hold_alias(text: &str) -> bool {
    text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
        .filter(|line| !line.trim_start().starts_with('#'))
        .any(|line| {
            let mut before = ' ';
            line.chars().any(|c| {
                let starts = before.is_whitespace() || "[{,:\u{feff}".contains(before);
                before = c;
                starts && matches!(c, '&' | '*')
            })
        })
}

/// The pack name pattern of the manifest schema.
fn valid_name(name: &str) -> bool {
    name.len() <= 200
        && name.split('/').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphanumeric())
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        })
}

#[cfg(test)]
mod tests {
    use super::initial_user_namespace;

    #[test]
    fn only_the_identity_map_is_the_initial_user_namespace() {
        let initial = "         0          0 4294967295\n";
        assert!(initial_user_namespace(Some(initial)));
        for other in [
            // `unshare -Ur`, a rootless container, a shifted or split range.
            "         0       1000          1\n",
            "0 100000 65536\n",
            "1000 1000 1\n",
            "0 1000 4294967295\n",
            "0 0 65536\n",
            "0 0 4294967295\n0 1000 1\n",
            "0 0\n",
            "",
        ] {
            assert!(!initial_user_namespace(Some(other)), "{other:?}");
        }
        assert!(!initial_user_namespace(None), "unreadable");
    }
}
