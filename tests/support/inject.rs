//! A signed, synced pack with patterns, and a workspace to inject into.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mcli_inject::{Catalog, InjectError, Plan};
use mcli_packs::{build, Pin, SourceSpec, SourcesConfig, Store, SyncOptions, TrustEntry};
use serde_json::{Map, Value};

use crate::packs::{write_private, World};

/// (id, files as (path, content), params file)
pub type PatternSpec<'a> = (&'a str, &'a [(&'a str, &'a str)], Option<&'a str>);

pub const PARAMS: &str = r#"{
  "name": {"required": true, "pattern": "[A-Za-z0-9_./{} -]{1,64}"},
  "greeting": {"required": false, "default": "hello"},
  "note": {"required": false}
}"#;

/// `(pattern file path, content)` of the golden pattern `golden/service`.
pub const GOLDEN: &[(&str, &str)] = &[
    (
        "src/{{name}}.rs",
        "// {{greeting}} from {{name}}\n// ${{ matrix.os }} {{ spaced }}\n",
    ),
    ("README.md", "# {{name}}\n{{note}}"),
];

/// Publishes `patterns` (id, files, params) as one signed pack and syncs it
/// into the mcli home `home`.
pub fn install(world: &World, home: &Path, patterns: &[PatternSpec]) {
    let src = tempfile::tempdir().unwrap();
    let mut yaml =
        "apiVersion: mcli/v1\nkind: Pack\nname: acme/scaffold\nversion: 1.0.0\nclass: platform\npatterns:\n"
            .to_string();
    for (i, (id, files, params)) in patterns.iter().enumerate() {
        yaml += &format!("  - id: {id}\n    version: 1.2.0\n    files: p{i}/files\n");
        for (path, content) in *files {
            let path = src.path().join(format!("p{i}/files/{path}"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        if let Some(params) = params {
            yaml += &format!("    params: p{i}/params.json\n");
            std::fs::create_dir_all(src.path().join(format!("p{i}"))).unwrap();
            std::fs::write(src.path().join(format!("p{i}/params.json")), params).unwrap();
        }
    }
    std::fs::write(src.path().join("mcli-pack.yaml"), yaml).unwrap();
    let (bundle, _) = build(src.path()).unwrap();
    let bytes = bundle.sign(&world.key, None).unwrap().to_bytes();
    world.put("repo", "acme/scaffold", "1.0.0", &bytes);
    std::fs::create_dir_all(home).unwrap();
    let repo = world.path("repo").display().to_string();
    write_private(
        &home.join("mcli-sources.yaml"),
        &format!(
            "packs:\n  - name: acme/scaffold\n    source: {repo}\n    constraint: ^1\n    pin: exact\n\
             trust:\n  - identity: org@test\n    key: \"{}\"\n",
            world.key.public_key()
        ),
    );
    let config = SourcesConfig {
        packs: vec![SourceSpec {
            name: "acme/scaffold".into(),
            source: repo,
            constraint: "^1".into(),
            pin: Pin::Exact,
        }],
        trust: vec![TrustEntry {
            identity: "org@test".into(),
            issuer: None,
            key: Some(world.key.public_key()),
        }],
    };
    let store = Store::new(home);
    let options = SyncOptions::new(store.home_lock(), SystemTime::now());
    let report = store.sync(&config, &options).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
}

pub struct Fixture {
    pub world: World,
    pub catalog: Catalog,
    pub root: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with(&[("golden/service", GOLDEN, Some(PARAMS))])
    }

    pub fn with(patterns: &[PatternSpec]) -> Self {
        let world = World::new();
        install(&world, &world.path("home"), patterns);
        let catalog = Catalog::load(&world.path("home"), SystemTime::now()).unwrap();
        let root = world.path("ws");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let root = root.canonicalize().unwrap();
        Self {
            world,
            catalog,
            root,
        }
    }

    pub fn inject(&self, params: &[(&str, &str)], target: &str) -> Result<Plan, InjectError> {
        self.catalog
            .inject("golden/service", &values(params), &self.root, target)
    }
}

pub fn values(params: &[(&str, &str)]) -> Map<String, Value> {
    params
        .iter()
        .map(|(k, v)| (k.to_string(), Value::from(*v)))
        .collect()
}

/// Every file, directory and link below `dir`, to show nothing changed.
pub fn tree(dir: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            let what = if meta.is_symlink() {
                format!("link {}", std::fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                walk(base, &path, out);
                "dir".into()
            } else {
                String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
            };
            out.insert(path.strip_prefix(base).unwrap().to_path_buf(), what);
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}
