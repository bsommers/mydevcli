//! A home with one installed security pack, a system file and an organisation
//! source, as the daemon sees them.
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mcli_agent::org::OrgSource;
use mcli_agent::settings::Settings;
use mcli_core::{Env, McliHome, Mode};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::{PolicySnapshot, RulePolicy};
use mcli_packs::{build, OrgSyncReport, SigningKey, SystemOrg};
use serde_json::Value;

use super::org::*;
use super::support::*;

pub const HOUR: Duration = Duration::from_secs(3600);

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

/// A document that sets `r/one` to `mode`, requires `org/sec` and approves one
/// server named for its sequence.
pub fn document(sequence: u64, mode: &str) -> String {
    format!(
        "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: {sequence}\n\
         rules:\n  r/one: {{mode: {mode}}}\n\
         require_packs:\n  - {{name: org/sec, min_version: 1.0.0}}\n\
         mcp:\n  servers:\n    - id: org/s{sequence}\n      \
         transport: {{http: {{url: \"https://forge.example.com/mcp\"}}}}\n      \
         tools: [{{name: run, digest: \"sha256:{}\"}}]\n",
        "a".repeat(64)
    )
}

pub struct Org {
    pub w: World,
    pub admin: SigningKey,
    pub home: McliHome,
}

impl Org {
    /// With the security pack installed and the system file in place.
    pub fn new() -> Self {
        let org = Self::without_system_file();
        org.system_file("");
        org
    }

    pub fn without_system_file() -> Self {
        let w = World::new();
        let admin = SigningKey::generate().unwrap();
        let home = McliHome::resolve(&OneVar(w.path("home"))).unwrap();
        home.ensure().unwrap();
        write_private(
            &home.root().join("mcli-sources.yaml"),
            &format!(
                "trust:\n  - identity: org@test\n    key: \"{}\"\n",
                w.key.public_key()
            ),
        );
        let org = Self { w, admin, home };
        org.install_pack("1.0.0");
        org
    }

    pub fn install_pack(&self, version: &str) {
        self.w
            .publish("repo", &pack("org/sec", version, "security"));
        let mut source = self.w.source("org/sec", "repo");
        source.pin = mcli_packs::Pin::Floating;
        let mut options = self.w.options();
        options.update = mcli_packs::Update::All;
        let config = self.w.config(vec![source]);
        let report = self.w.store().sync(&config, &options).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
    }

    /// What a same-user process can do: add its own key to the sources file
    /// and install a pack of the required name signed with it.
    pub fn substitute_pack(&self, version: &str) {
        let own = SigningKey::generate().unwrap();
        write_private(
            &self.home.root().join("mcli-sources.yaml"),
            &format!(
                "trust:\n  - identity: self@test\n    key: \"{}\"\n",
                own.public_key()
            ),
        );
        let src = tempfile::tempdir().unwrap();
        source_tree(src.path(), &pack("org/sec", version, "security"));
        let (bundle, _) = build(src.path()).unwrap();
        let bytes = bundle.sign(&own, None).unwrap().to_bytes();
        self.w.put("own", "org/sec", version, &bytes);
        let mut config = self.w.config(vec![self.w.source("org/sec", "own")]);
        config.trust[0].identity = "self@test".into();
        config.trust[0].key = Some(own.public_key());
        let mut options = self.w.options();
        options.update = mcli_packs::Update::All;
        // The old lock names another signer.
        std::fs::remove_file(&options.lock_path).unwrap();
        let report = self.w.store().sync(&config, &options).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
    }

    /// Installs the publisher's `required` pack and, next to it, `rival`,
    /// signed by a key the user added to the sources file. Both are trusted.
    pub fn install_rival(&self, required: &Spec, rival: &Spec) {
        self.install_expiring_rival(required, None, rival);
    }

    /// As [`Org::install_rival`], where the required pack's signature lasts
    /// only that long.
    pub fn install_expiring_rival(&self, required: &Spec, lasts: Option<Duration>, rival: &Spec) {
        let own = SigningKey::generate().unwrap();
        write_private(
            &self.home.root().join("mcli-sources.yaml"),
            &format!(
                "trust:\n  - identity: org@test\n    key: \"{}\"\n  \
                 - identity: self@test\n    key: \"{}\"\n",
                self.w.key.public_key(),
                own.public_key()
            ),
        );
        let expires = lasts.map(|lasts| {
            let at = SystemTime::now() + lasts;
            at.duration_since(UNIX_EPOCH).unwrap().as_secs()
        });
        let signed = self.w.signed(required, expires);
        self.w.put("base", required.name, required.version, &signed);
        let src = tempfile::tempdir().unwrap();
        source_tree(src.path(), rival);
        let (bundle, _) = build(src.path()).unwrap();
        let bytes = bundle.sign(&own, None).unwrap().to_bytes();
        self.w.put("own", rival.name, rival.version, &bytes);
        let mut config = self.w.config(vec![
            self.w.source(required.name, "base"),
            self.w.source(rival.name, "own"),
        ]);
        let mut theirs = config.trust[0].clone();
        theirs.identity = "self@test".into();
        theirs.key = Some(own.public_key());
        config.trust.push(theirs);
        let mut options = self.w.options();
        options.update = mcli_packs::Update::All;
        let _ = std::fs::remove_file(&options.lock_path);
        if lasts.is_some() {
            options.now = SystemTime::now();
        }
        let report = self.w.store().sync(&config, &options).unwrap();
        assert!(report.failures.is_empty(), "{report:?}");
    }

    pub fn system_file(&self, more: &str) {
        let mut text = system_text(&self.w, &self.admin.public_key(), "[org]", more);
        // The publisher of the required pack.
        text += &format!(
            "  - identity: org@test\n    key: \"{}\"\n",
            self.w.key.public_key()
        );
        install(&self.w, &text);
    }

    /// Makes the bundle optional, as `required: false` in the system file does.
    pub fn optional(&self) {
        let file = self.w.path(FILE);
        let text = std::fs::read_to_string(file).unwrap();
        install(&self.w, &text.replace("required: true", "required: false"));
    }

    /// What a same-user process can do: rewrite one of the home's JSON files.
    pub fn tamper(&self, file: &str, change: impl FnOnce(&mut Value)) {
        let path = self.home.root().join(file);
        let mut value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    /// A signed organisation bundle that expires `lasts` from now.
    pub fn bundle(&self, version: &str, document: &str, lasts: Duration) -> Vec<u8> {
        let src = tempfile::tempdir().unwrap();
        org_tree(src.path(), NAME, version, "");
        std::fs::write(src.path().join("org-config.yaml"), document).unwrap();
        let (bundle, _) = build(src.path()).unwrap();
        let expires = (SystemTime::now() + lasts)
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let signed = bundle.sign(&self.admin, Some(expires)).unwrap();
        signed.to_bytes()
    }

    pub fn put(&self, version: &str, bytes: &[u8]) {
        self.w.put("orgrepo", NAME, version, bytes);
    }

    /// What `mcli sync` does.
    pub fn sync(&self) -> OrgSyncReport {
        let system = load_system(&self.w).unwrap().unwrap();
        self.w.store().sync_org(&system, SystemTime::now()).unwrap()
    }

    /// Publishes and syncs a release that is good for an hour.
    pub fn release(&self, version: &str, document: &str) {
        self.put(version, &self.bundle(version, document, HOUR));
        let report = self.sync();
        assert!(report.failure.is_none(), "{report:?}");
    }

    pub fn source(&self) -> OrgSource {
        let anchor = self.w.dir.path().to_path_buf();
        let me = me();
        OrgSource::new(&self.home, move || {
            SystemOrg::load_from(&anchor, Path::new(FILE), me)
        })
    }

    /// The cached organisation bundle of a running daemon.
    pub fn org_blob(&self, daemon: &Daemon) -> PathBuf {
        let status = daemon.status();
        let digest = status["bundle"]["digest"].as_str().unwrap();
        let name = format!("packs/blobs/{}.mcpack", &digest["sha256:".len()..]);
        self.home.root().join(name)
    }
}

/// A daemon's state: the rules, and the organisation read on top of them.
pub struct Daemon {
    pub settings: Arc<Settings>,
    pub source: OrgSource,
    clean: bool,
}

impl Daemon {
    pub fn start(org: &Org) -> Self {
        let host = EvaluatorHost::new(
            mcli_engine::evaluators(),
            Arc::new(PolicySnapshot::default()),
            HostLimits::default(),
        );
        let mut daemon = Self {
            settings: Arc::new(Settings::new(Arc::new(host), Some(&org.home))),
            source: org.source(),
            clean: false,
        };
        daemon.reload(org);
        daemon
    }

    /// One turn of the reload thread. Returns the lineage of a new bundle.
    pub fn reload(&mut self, _org: &Org) -> Vec<Vec<Value>> {
        let now = SystemTime::now();
        self.source.refresh(&self.settings, now, &mut self.clean)
    }

    /// The rule `r/one` as enforced.
    pub fn rule(&self) -> RulePolicy {
        self.settings.host().snapshot().rules["r/one"].clone()
    }

    pub fn mode(&self) -> Mode {
        self.settings.host().snapshot().rules["r/one"].mode
    }

    pub fn state(&self) -> mcli_contracts::OrgState {
        self.settings.org_mcp(SystemTime::now()).state
    }

    pub fn servers(&self) -> Vec<String> {
        let answer = self.settings.org_mcp(SystemTime::now());
        answer.servers.into_iter().map(|s| s.id).collect()
    }

    pub fn status(&self) -> Value {
        self.settings.effective(None)["org"].clone()
    }
}
