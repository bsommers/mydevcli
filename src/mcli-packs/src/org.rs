//! The organisation bundle: verified with the system file's keys only, synced
//! into the pack cache, and reverified on every load (ADR 0008).

use std::fmt;
use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_contracts::PackClass;
use semver::Version;

use crate::bundle::{Bundle, ORG_CONFIG};
use crate::files::atomic_write;
use crate::sign::{check, Signer, VerifiedPack, VerifyError};
use crate::source::{open_source, PackRef, SourceError};
use crate::store::{unix, FailureKind, OrgEntry, PackChange, PackFailure, Store, SyncError};
use crate::system::SystemOrg;

/// The furthest ahead an organisation bundle may expire, which bounds how long
/// an old one can be replayed.
pub const ORG_MAX_EXPIRY: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrgError {
    /// Nothing has been synced under the system file's name.
    Missing,
    /// The stored state or the cache cannot be read.
    Cache(String),
    Verify(VerifyError),
    /// Signed by an organisation key, and still not acceptable.
    Refused(String),
}

impl fmt::Display for OrgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("no organisation bundle is installed; run `mcli sync`"),
            Self::Cache(why) | Self::Refused(why) => f.write_str(why),
            Self::Verify(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for OrgError {}

/// A verified organisation bundle. The document's `sequence` is the reader's to
/// check, and it must stop using the document at [`OrgBundle::expires`].
#[derive(Debug, Clone)]
pub struct OrgBundle {
    pack: VerifiedPack,
    version: Version,
    expires: SystemTime,
}

impl OrgBundle {
    /// The bytes of `org-config.yaml`, not yet parsed.
    pub fn config(&self) -> &[u8] {
        &self.pack.files()[ORG_CONFIG]
    }
    pub fn name(&self) -> &str {
        &self.pack.manifest().name
    }
    pub fn version(&self) -> &Version {
        &self.version
    }
    pub fn digest(&self) -> &str {
        self.pack.digest()
    }
    pub fn signer(&self) -> &Signer {
        self.pack.signer()
    }
    pub fn expires(&self) -> SystemTime {
        self.expires
    }
    /// As [`VerifiedPack::provenance`].
    pub fn provenance(&self) -> Vec<serde_json::Value> {
        self.pack.provenance()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrgSyncReport {
    /// The installed version, if it verifies, whether or not this sync worked.
    pub version: Option<String>,
    pub changed: Option<PackChange>,
    pub failure: Option<PackFailure>,
    /// `org:<failure>` and `trust:<identity>:<why>`.
    pub degraded: Vec<String>,
}

impl SystemOrg {
    /// Signature by an `org` key, class `org`, this file's name, an expiry no
    /// more than [`ORG_MAX_EXPIRY`] ahead, and at least `min_version`.
    pub fn verify(&self, bytes: &[u8], now: SystemTime) -> Result<OrgBundle, OrgError> {
        let verify = OrgError::Verify;
        let b = Bundle::from_bytes(bytes).map_err(|e| verify(VerifyError::Malformed(e)))?;
        let keys = |org| {
            self.keys
                .iter()
                .filter(move |k| k.org == org)
                .map(|k| (k.identity.as_str(), k.public.clone()))
        };
        let Some((signer, statement)) = check(&b, keys(true)).map_err(verify)? else {
            let why = match check(&b, keys(false)).map_err(verify)? {
                Some((signer, _)) => format!("the key of {} lacks the `org` role", signer.identity),
                None => "no key with the `org` role in the system file made this signature".into(),
            };
            return Err(verify(VerifyError::Role(why)));
        };
        let expires = statement.expires;
        let pack = VerifiedPack::assemble(&b, signer, statement, now).map_err(verify)?;
        let manifest = pack.manifest();
        if manifest.class != PackClass::Org {
            return Err(verify(VerifyError::Role(format!(
                "{} is not of class org, which is all an `org` role signs",
                pack.id()
            ))));
        }
        if manifest.name != self.name() {
            return Err(OrgError::Refused(format!(
                "the bundle is {}, not {}",
                manifest.name,
                self.name()
            )));
        }
        let Some(expires) = expires else {
            return Err(OrgError::Refused("the signature has no expiry".into()));
        };
        if pack.expired() {
            return Err(verify(VerifyError::Expired));
        }
        if expires > unix(now).saturating_add(ORG_MAX_EXPIRY.as_secs()) {
            return Err(OrgError::Refused(
                "the signature expires more than 30 days ahead".into(),
            ));
        }
        let version = Version::parse(&manifest.version)
            .map_err(|e| OrgError::Refused(format!("version: {e}")))?;
        if let Some(min) = self.min_version().filter(|min| version < **min) {
            return Err(OrgError::Refused(format!(
                "{version} is below the minimum version {min}"
            )));
        }
        Ok(OrgBundle {
            pack,
            version,
            expires: UNIX_EPOCH + Duration::from_secs(expires),
        })
    }
}

impl SystemOrg {
    /// Whether `bytes` is the pack `name@version` of this digest, signed by a
    /// key of this file with the `packs` role. `Some(true)` once that signature
    /// has expired.
    fn vouches(
        &self,
        bytes: &[u8],
        name: &str,
        version: &str,
        digest: &str,
        now: SystemTime,
    ) -> Option<bool> {
        let b = Bundle::from_bytes(bytes).ok()?;
        let keys = self
            .keys
            .iter()
            .filter(|k| k.packs)
            .map(|k| (k.identity.as_str(), k.public.clone()));
        let (signer, statement) = check(&b, keys).ok()??;
        let pack = VerifiedPack::assemble(&b, signer, statement, now).ok()?;
        let manifest = pack.manifest();
        (manifest.name == name && manifest.version == version && pack.digest() == digest)
            .then(|| pack.expired())
    }

    /// The document of the bundle of this digest, if an `org` key of this file
    /// signed it under this file's name, however long ago.
    fn signed_config(&self, bytes: &[u8], digest: &str) -> Option<Vec<u8>> {
        let b = Bundle::from_bytes(bytes).ok()?;
        let keys = self
            .keys
            .iter()
            .filter(|k| k.org)
            .map(|k| (k.identity.as_str(), k.public.clone()));
        let (signer, statement) = check(&b, keys).ok()??;
        let pack = VerifiedPack::assemble(&b, signer, statement, UNIX_EPOCH).ok()?;
        let manifest = pack.manifest();
        let ours = manifest.class == PackClass::Org
            && manifest.name == self.name()
            && pack.digest() == digest;
        ours.then(|| pack.files().get(ORG_CONFIG).cloned())?
    }
}

impl Store {
    /// Whether the cached bundle of an installed pack is one the system file
    /// vouches for now, which is what meets a requirement. It makes no pack
    /// trusted: loading still uses the configured trust only.
    pub fn vouched_by_system(
        &self,
        system: &SystemOrg,
        name: &str,
        version: &str,
        digest: &str,
        now: SystemTime,
    ) -> bool {
        self.blob(digest)
            .is_ok_and(|bytes| system.vouches(&bytes, name, version, digest, now) == Some(false))
    }

    /// As [`Store::vouched_by_system`], an expired signature included. Only for
    /// which pack's rules give way: an expired required pack must not become
    /// replaceable.
    pub fn signed_by_system(
        &self,
        system: &SystemOrg,
        name: &str,
        version: &str,
        digest: &str,
        now: SystemTime,
    ) -> bool {
        self.blob(digest)
            .is_ok_and(|bytes| system.vouches(&bytes, name, version, digest, now).is_some())
    }

    /// The documents of the cached bundles, of the `recorded` digest and of the
    /// installed one, that an `org` key signed. Expiry is not judged: this is
    /// for what must still hold, never for what is granted.
    pub fn signed_org_configs(&self, system: &SystemOrg, recorded: Option<&str>) -> Vec<Vec<u8>> {
        let installed = self
            .state()
            .ok()
            .and_then(|state| state.org)
            .filter(|e| e.name == system.name())
            .map(|e| e.digest);
        let mut digests: Vec<&str> = recorded.into_iter().chain(installed.as_deref()).collect();
        digests.dedup();
        digests
            .into_iter()
            .filter_map(|digest| system.signed_config(&self.blob(digest).ok()?, digest))
            .collect()
    }

    /// The installed organisation bundle, from local files only, verified again.
    pub fn load_org(&self, system: &SystemOrg, now: SystemTime) -> Result<OrgBundle, OrgError> {
        let state = self.state().map_err(OrgError::Cache)?;
        let entry = state
            .org
            .filter(|e| e.name == system.name())
            .ok_or(OrgError::Missing)?;
        self.installed(&entry, system, now)
    }

    fn installed(
        &self,
        entry: &OrgEntry,
        system: &SystemOrg,
        now: SystemTime,
    ) -> Result<OrgBundle, OrgError> {
        let bytes = self
            .blob(&entry.digest)
            .map_err(|e| OrgError::Cache(format!("cache: {e}")))?;
        let org = system.verify(&bytes, now)?;
        if org.digest() != entry.digest || org.version().to_string() != entry.version {
            return Err(OrgError::Cache("cache holds another bundle".into()));
        }
        Ok(org)
    }

    /// Fetches the newest release from the system file's source and activates
    /// it. A release that fails leaves the installed one. An older version than
    /// one already activated is refused, and nothing overrides that.
    pub fn sync_org(
        &self,
        system: &SystemOrg,
        now: SystemTime,
    ) -> Result<OrgSyncReport, SyncError> {
        let io = |e: io::Error| SyncError::Io(format!("organisation bundle: {e}"));
        let _guard = self.lock_writers().map_err(io)?;
        let mut state = self.state().map_err(SyncError::State)?;
        let name = system.name();
        let previous = state.org.clone().filter(|e| e.name == name);
        let floor = state
            .org_seen
            .get(name)
            .and_then(|v| Version::parse(v).ok());
        let mut report = OrgSyncReport {
            degraded: system
                .rejected()
                .iter()
                .map(|r| format!("trust:{}:{}", r.identity, r.kind))
                .collect(),
            ..OrgSyncReport::default()
        };
        match fetch(system, previous.as_ref(), floor.as_ref(), now) {
            Ok((org, bytes)) => {
                let version = org.version().to_string();
                let digest = org.digest().to_string();
                let path = self
                    .blob_path(&digest)
                    .ok_or_else(|| SyncError::State(format!("bad digest {digest}")))?;
                if self.blob(&digest).ok().as_ref() != Some(&bytes) {
                    atomic_write(&path, &bytes, 0o600).map_err(io)?;
                }
                if previous.as_ref().map(|e| &e.digest) != Some(&digest) {
                    report.changed = Some(PackChange {
                        name: name.to_string(),
                        from: previous.map(|e| e.version),
                        to: version.clone(),
                    });
                }
                state.org_seen.insert(name.to_string(), version.clone());
                state.org = Some(OrgEntry {
                    name: name.to_string(),
                    version: version.clone(),
                    digest,
                });
                let bytes =
                    serde_json::to_vec(&state).map_err(|e| SyncError::State(e.to_string()))?;
                atomic_write(&self.state_path(), &bytes, 0o600).map_err(io)?;
                report.version = Some(version);
            }
            Err((kind, message)) => {
                report.version = previous
                    .and_then(|e| self.installed(&e, system, now).ok())
                    .map(|org| org.version().to_string());
                report.degraded.push(format!("org:{}", kind.label()));
                report.failure = Some(PackFailure {
                    name: name.to_string(),
                    kind,
                    message,
                });
            }
        }
        Ok(report)
    }
}

/// The newest release of the source, verified and fit to replace `previous`.
fn fetch(
    system: &SystemOrg,
    previous: Option<&OrgEntry>,
    floor: Option<&Version>,
    now: SystemTime,
) -> Result<(OrgBundle, Vec<u8>), (FailureKind, String)> {
    let failed = |e: SourceError| {
        let kind = match e {
            SourceError::Unavailable(_) => FailureKind::Disconnected,
            SourceError::NotFound(_) => FailureKind::Missing,
            SourceError::Invalid(_) => FailureKind::Rejected,
            SourceError::Unsupported(_) => FailureKind::Unsupported,
        };
        (kind, e.to_string())
    };
    let source = open_source(system.source()).map_err(failed)?;
    let Some(version) = source.versions(system.name()).map_err(failed)?.pop() else {
        return Err((FailureKind::Missing, "the source has no release".into()));
    };
    if let Some(floor) = floor.filter(|floor| version < **floor) {
        return Err((
            FailureKind::Downgrade,
            format!("{version} is older than {floor}, already seen"),
        ));
    }
    let bytes = source
        .fetch(&PackRef {
            name: system.name().to_string(),
            version: version.clone(),
        })
        .map_err(failed)?
        .to_bytes();
    let rejected = |why: String| (FailureKind::Rejected, format!("{version}: {why}"));
    let org = system
        .verify(&bytes, now)
        .map_err(|e| rejected(e.to_string()))?;
    if *org.version() != version {
        return Err(rejected(format!("the bundle is {}", org.version())));
    }
    let replaced =
        previous.is_some_and(|e| e.version == version.to_string() && e.digest != org.digest());
    if replaced {
        return Err(rejected(
            "other contents than the installed release of this version".into(),
        ));
    }
    Ok((org, bytes))
}
