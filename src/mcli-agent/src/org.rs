//! The organisation document the daemon enforces (ADR 0008). The daemon is the
//! only reader of the bundle. It never fetches: `mcli sync` does.
//!
//! - No system file: no organisation layer.
//! - No usable bundle: the strict state. Nothing is loosened, no server is
//!   approved, and the last verified `require_packs` still holds. `required:
//!   false` excuses never having had a bundle, not losing an accepted one.
//! - A verified bundle with an unreadable document: the last good one stays
//!   until it expires.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use mcli_config::{parse_org, required_packs, OrgDocument, Parsed};
use mcli_contracts::{OrgMcpServer, OrgState, RequiredPack, TelemetryBundle};
use mcli_core::McliHome;
use mcli_packs::{OrgBundle, OrgError, Store, SystemError, SystemOrg};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::rules::{self, Anchor, InstalledPack};
use crate::settings::Settings;

/// In the mcli home. The user can edit it: the system file's `min_version` and
/// the bundle's expiry are what hold against that.
pub const STATE_FILE: &str = "org-state.json";

const MAX_STATE: u64 = 256 * 1024;

/// What is known of the bundle in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    pub name: String,
    pub version: String,
    pub sequence: u64,
    pub digest: String,
    pub signer: String,
    pub expires: SystemTime,
}

impl BundleInfo {
    /// What an event says of it: never its content.
    pub(crate) fn telemetry(&self) -> TelemetryBundle {
        TelemetryBundle {
            digest: self.digest.clone(),
            sequence: Some(self.sequence),
            signer: self.signer.clone(),
        }
    }
}

/// Rules and approvals together, replaced as one.
#[derive(Debug, Clone)]
pub struct InForce {
    pub state: OrgState,
    /// The `Org` layer; only in state `ok`.
    pub layer: Option<Parsed>,
    /// Approved servers; only in state `ok`.
    pub servers: Vec<OrgMcpServer>,
    /// Kept in the strict state too.
    pub require_packs: Vec<RequiredPack>,
    /// Digests of the installed required packs that the system file vouches for.
    pub anchored: BTreeSet<String>,
    pub bundle: Option<BundleInfo>,
    /// Why the installed bundle is not the one in force. Local display only: it
    /// can quote the document.
    pub error: Option<String>,
    /// The bundle `error` is about, when one verified.
    pub refused: Option<TelemetryBundle>,
}

impl Default for InForce {
    fn default() -> Self {
        Self {
            state: OrgState::None,
            layer: None,
            servers: Vec::new(),
            require_packs: Vec::new(),
            anchored: BTreeSet::new(),
            bundle: None,
            error: None,
            refused: None,
        }
    }
}

impl InForce {
    /// Nothing the organisation could grant.
    pub(crate) fn strict(require_packs: Vec<RequiredPack>, why: String) -> Self {
        Self {
            state: OrgState::Strict,
            require_packs,
            error: Some(why),
            ..Self::default()
        }
    }
}

/// What survives a restart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// The system file's bundle name.
    name: String,
    /// The highest sequence accepted.
    sequence: u64,
    /// The last bundle accepted; reverified before any use.
    digest: String,
    require_packs: Vec<RequiredPack>,
}

type Loader = Box<dyn Fn() -> Result<Option<SystemOrg>, SystemError> + Send>;

/// Loads and judges the organisation bundle.
pub struct OrgSource {
    home: McliHome,
    system: Loader,
    record: Record,
}

impl OrgSource {
    /// What the daemon uses: the fixed system file.
    pub fn system(home: &McliHome) -> Self {
        Self::new(home, SystemOrg::load)
    }

    /// For tests, which cannot write the system file. A program must use
    /// [`OrgSource::system`].
    #[doc(hidden)]
    pub fn new(
        home: &McliHome,
        system: impl Fn() -> Result<Option<SystemOrg>, SystemError> + Send + 'static,
    ) -> Self {
        Self {
            home: home.clone(),
            system: Box::new(system),
            record: read_record(&home.root().join(STATE_FILE)),
        }
    }

    /// Looks again at the organisation and the installed packs, and puts both
    /// in force. The organisation is read first, because what it requires
    /// decides which packs' rules are protected. `clean` is as in
    /// [`crate::rules`]. Returns the lineage of what was newly taken up.
    pub fn refresh(
        &mut self,
        settings: &Settings,
        now: SystemTime,
        clean: &mut bool,
    ) -> Vec<Vec<Value>> {
        let system = (self.system)();
        let (mut next, provenance) = self.look(&system, now);
        let anchor = Anchor {
            system: system.as_ref().ok().and_then(Option::as_ref),
            required: &next.require_packs,
        };
        let mut graphs = rules::refresh(settings, &self.home, now, clean, anchor);
        if let Ok(Some(system)) = &system {
            next.anchored = self.anchored(system, &settings.installed(), &next.require_packs, now);
        }
        let info = next.bundle.clone();
        if let (true, Some(info)) = (settings.set_org(next), info) {
            let revision = settings.host().snapshot().revision.clone();
            graphs.extend([provenance, lineage(&info, &revision)]);
        }
        graphs
    }

    /// The installed required packs that the system file's `packs` keys signed.
    fn anchored(
        &self,
        system: &SystemOrg,
        installed: &[InstalledPack],
        required: &[RequiredPack],
        now: SystemTime,
    ) -> BTreeSet<String> {
        let store = Store::new(self.home.root());
        installed
            .iter()
            .filter(|p| required.iter().any(|r| r.name == p.name))
            .filter(|p| store.vouched_by_system(system, &p.name, &p.version, &p.digest, now))
            .map(|p| p.digest.clone())
            .collect()
    }

    /// The new state, and the pack provenance of its bundle.
    fn look(
        &mut self,
        system: &Result<Option<SystemOrg>, SystemError>,
        now: SystemTime,
    ) -> (InForce, Vec<Value>) {
        let none = Vec::new;
        let system = match system {
            Ok(Some(system)) => system,
            Ok(None) => return (InForce::default(), none()),
            // The bundle name is unknown, so whatever was last required holds.
            Err(e) => {
                // No key can be read, so the record is all there is.
                let kept = self.record.require_packs.clone();
                return (InForce::strict(kept, e.to_string()), none());
            }
        };
        let name = system.name();
        let bundle = match Store::new(self.home.root()).load_org(system, now) {
            Ok(bundle) => bundle,
            Err(OrgError::Missing) if !system.required() && self.record.name != name => {
                return (InForce::default(), none())
            }
            Err(e) => return (self.strict(system, e.to_string()), none()),
        };
        let document = match parse_org(bundle.config()) {
            Ok(document) => document,
            Err(why) => {
                // The last good one, verified again against today's system file.
                let mut next = match self.last_good(system, now) {
                    Some((good, document)) => (in_force(&good, document), good.provenance()),
                    None => (self.strict(system, why.clone()), none()),
                };
                next.0.error = Some(why);
                next.0.refused = Some(refused(&bundle, None));
                return next;
            }
        };
        let seen = self.seen(name);
        if document.sequence < seen {
            let why = format!(
                "sequence {} is older than {seen}, already seen",
                document.sequence
            );
            let mut next = self.strict(system, why);
            next.refused = Some(refused(&bundle, Some(document.sequence)));
            return (next, none());
        }
        let next = in_force(&bundle, document);
        self.remember(Record {
            name: name.to_string(),
            sequence: next.bundle.as_ref().map_or(seen, |b| b.sequence),
            digest: bundle.digest().to_string(),
            require_packs: next.require_packs.clone(),
        });
        (next, bundle.provenance())
    }

    fn seen(&self, name: &str) -> u64 {
        match self.record.name == name {
            true => self.record.sequence,
            false => 0,
        }
    }

    fn strict(&self, system: &SystemOrg, why: String) -> InForce {
        InForce::strict(kept_requirements(&self.home, &self.record, system), why)
    }

    fn last_good(&self, system: &SystemOrg, now: SystemTime) -> Option<(OrgBundle, OrgDocument)> {
        if self.record.name != system.name() {
            return None;
        }
        // The cache layout of `mcli-packs`. If it moves, nothing is kept.
        let hex = self.record.digest.strip_prefix("sha256:")?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let file = self.home.root().join(format!("packs/blobs/{hex}.mcpack"));
        let size = fs::metadata(&file).ok().filter(|m| m.is_file())?.len();
        if size > mcli_packs::MAX_BUNDLE_BYTES as u64 {
            return None;
        }
        let bundle = system.verify(&fs::read(file).ok()?, now).ok()?;
        let document = parse_org(bundle.config()).ok()?;
        (document.sequence >= self.record.sequence).then_some((bundle, document))
    }

    fn remember(&mut self, record: Record) {
        if record == self.record {
            return;
        }
        let path = self.home.root().join(STATE_FILE);
        if let Err(e) = write_record(&path, &record) {
            tracing::warn!(error = %e, "the organisation sequence could not be saved");
        }
        self.record = record;
    }
}

/// A bundle that verified and is not used. Its sequence is unknown when the
/// document cannot be read.
fn refused(bundle: &OrgBundle, sequence: Option<u64>) -> TelemetryBundle {
    TelemetryBundle {
        digest: bundle.digest().to_string(),
        sequence,
        signer: bundle.signer().identity.clone(),
    }
}

fn in_force(bundle: &OrgBundle, document: OrgDocument) -> InForce {
    let require_packs = required_packs(std::slice::from_ref(&document.layer));
    InForce {
        state: OrgState::Ok,
        layer: Some(document.layer),
        servers: document.servers,
        require_packs,
        anchored: BTreeSet::new(),
        bundle: Some(BundleInfo {
            name: bundle.name().to_string(),
            version: bundle.version().to_string(),
            sequence: document.sequence,
            digest: bundle.digest().to_string(),
            signer: bundle.signer().identity.clone(),
            expires: bundle.expires(),
        }),
        error: None,
        refused: None,
    }
}

/// What still holds when nothing is in force: the recorded requirements, and
/// those of the signed bundles still cached, so that editing the record removes
/// none. The higher `min_version` of a name wins.
fn kept_requirements(home: &McliHome, record: &Record, system: &SystemOrg) -> Vec<RequiredPack> {
    let ours = record.name == system.name();
    let mut all = match ours {
        true => record.require_packs.clone(),
        false => Vec::new(),
    };
    let recorded = ours.then_some(record.digest.as_str());
    let floor = |p: &RequiredPack| {
        let version = p.min_version.as_deref();
        version.and_then(|v| Version::parse(v).ok())
    };
    for config in Store::new(home.root()).signed_org_configs(system, recorded) {
        let Ok(document) = parse_org(&config) else {
            continue;
        };
        for wanted in required_packs(std::slice::from_ref(&document.layer)) {
            match all.iter_mut().find(|p| p.name == wanted.name) {
                Some(have) if floor(&wanted) > floor(have) => *have = wanted,
                Some(_) => {}
                None => all.push(wanted),
            }
        }
    }
    all
}

/// [`kept_requirements`] from the saved record. For a reader other than the
/// daemon, which judges the bundle itself.
pub(crate) fn recorded_requirements(home: &McliHome, system: &SystemOrg) -> Vec<RequiredPack> {
    let record = read_record(&home.root().join(STATE_FILE));
    kept_requirements(home, &record, system)
}

/// A missing or damaged record is an empty one.
fn read_record(path: &PathBuf) -> Record {
    let small = fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_STATE);
    small
        .then(|| fs::read(path).ok())
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_record(path: &PathBuf, record: &Record) -> io::Result<()> {
    let bytes = serde_json::to_vec(record)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH);
    let aside = path.with_extension(format!(
        "{}-{}",
        std::process::id(),
        stamp.map_or(0, |d| d.as_nanos())
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&aside)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&aside, path));
    if written.is_err() {
        let _ = fs::remove_file(&aside);
    }
    written
}

/// Keeps an identity or name usable inside an IRI.
fn iri_part(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"@_.-/+:".contains(&b);
    text.bytes()
        .take(200)
        .map(|b| match plain(b) {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

/// G15: the digest, its sequence and signer, and the rules made with it.
fn lineage(info: &BundleInfo, revision: &str) -> Vec<Value> {
    let id = |iri: &str| json!({ "@id": iri });
    let config = format!("urn:mcli:config:{}", info.digest);
    let name = iri_part(&info.name);
    let pack = format!("urn:mcli:pack:{name}@{}#{}", info.version, info.digest);
    let sequence = format!("urn:mcli:org-sequence:{name}/{}", info.sequence);
    let signer = format!("urn:mcli:signer:{}", iri_part(&info.signer));
    vec![
        json!({ "@id": signer, "@type": "prov:Agent" }),
        json!({
            "@id": config,
            "@type": "prov:Entity",
            "prov:wasDerivedFrom": [id(&pack), id(&sequence)],
            "prov:wasAttributedTo": id(&signer),
        }),
        json!({
            "@id": format!("urn:mcli:config:{revision}"),
            "@type": "prov:Entity",
            "prov:wasDerivedFrom": [id(&config)],
        }),
    ]
}
