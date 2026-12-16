//! Signed test packs in temp directories. Keys are generated per test run.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use mcli_packs::{
    build, bundle_file_name, Pin, SigningKey, SourceSpec, SourcesConfig, Store, SyncOptions,
    SyncReport, TrustEntry, TrustRoot, VerifiedPack,
};

pub const NOW: u64 = 1_800_000_000;

pub fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)
}

pub struct Spec<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub class: &'a str,
    /// (rule id, default_mode, extra YAML keys such as `bypassable: true`)
    pub rules: &'a [(&'a str, &'a str, &'a str)],
    pub extra: &'a str,
}

pub fn pack<'a>(name: &'a str, version: &'a str, class: &'a str) -> Spec<'a> {
    Spec {
        name,
        version,
        class,
        rules: &[("r/one", "enforce", "")],
        extra: "",
    }
}

pub fn source_tree(dir: &Path, spec: &Spec) {
    let mut yaml = format!(
        "apiVersion: mcli/v1\nkind: Pack\nname: {}\nversion: {}\nclass: {}\n{}rules:\n",
        spec.name, spec.version, spec.class, spec.extra
    );
    std::fs::create_dir_all(dir.join("rules")).unwrap();
    for (i, (id, mode, extra)) in spec.rules.iter().enumerate() {
        yaml += &format!(
            "  - id: {id}\n    engine: treesitter\n    language: rust\n    source: rules/{i}.scm\n    \
             remediation: rules/{i}.md\n    severity: high\n    default_mode: \"{mode}\"\n    \
             on_unavailable: fail_closed\n"
        );
        for line in extra.lines() {
            yaml += &format!("    {line}\n");
        }
        std::fs::write(
            dir.join(format!("rules/{i}.scm")),
            format!("; {} {}\n", spec.name, spec.version),
        )
        .unwrap();
        std::fs::write(dir.join(format!("rules/{i}.md")), "fix it\n").unwrap();
    }
    std::fs::write(dir.join("mcli-pack.yaml"), yaml).unwrap();
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub key: SigningKey,
}

impl World {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            key: SigningKey::generate().unwrap(),
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn trust(&self) -> TrustRoot {
        TrustRoot {
            entries: vec![TrustEntry {
                identity: "org@test".into(),
                issuer: None,
                key: Some(self.key.public_key()),
                roles: vec![mcli_packs::Role::Packs],
            }],
        }
    }

    /// Bytes of a built and signed pack.
    pub fn signed(&self, spec: &Spec, expires: Option<u64>) -> Vec<u8> {
        let src = tempfile::tempdir().unwrap();
        source_tree(src.path(), spec);
        let (bundle, _) = build(src.path()).unwrap();
        bundle.sign(&self.key, expires).unwrap().to_bytes()
    }

    pub fn verified(&self, spec: &Spec) -> VerifiedPack {
        VerifiedPack::verify(&self.signed(spec, None), &self.trust(), now()).unwrap()
    }

    /// Publish into the source directory `repo`.
    pub fn publish(&self, repo: &str, spec: &Spec) -> PathBuf {
        self.put(repo, spec.name, spec.version, &self.signed(spec, None))
    }

    pub fn put(&self, repo: &str, name: &str, version: &str, bytes: &[u8]) -> PathBuf {
        let dir = self.path(repo);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(bundle_file_name(name, version));
        std::fs::write(&file, bytes).unwrap();
        file
    }

    pub fn source(&self, name: &str, repo: &str) -> SourceSpec {
        SourceSpec {
            name: name.into(),
            source: self.path(repo).display().to_string(),
            constraint: "^1".into(),
            pin: Pin::Exact,
        }
    }

    pub fn config(&self, packs: Vec<SourceSpec>) -> SourcesConfig {
        SourcesConfig {
            packs,
            trust: self.trust().entries,
        }
    }

    pub fn store(&self) -> Store {
        Store::new(&self.path("home"))
    }

    pub fn options(&self) -> SyncOptions {
        SyncOptions::new(self.path("mcli.lock"), now())
    }

    pub fn sync(&self, config: &SourcesConfig) -> SyncReport {
        self.store().sync(config, &self.options()).unwrap()
    }
}

/// A file only the owner can write, as a sources config must be.
pub fn write_private(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
