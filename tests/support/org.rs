//! A signed organisation bundle and a system file in a temp directory.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use mcli_packs::{build, SigningKey, SystemError, SystemOrg};

use super::support::{World, NOW};

pub const NAME: &str = "org/config";
pub const DOCUMENT: &str = "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\n";
pub const DAY: u64 = 86_400;
pub const FILE: &str = "etc/mcli/org.yaml";

pub fn me() -> u32 {
    rustix::process::geteuid().as_raw()
}

pub fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A source tree of class `org`, with `extra` manifest lines.
pub fn org_tree(dir: &Path, name: &str, version: &str, extra: &str) {
    let manifest = format!(
        "apiVersion: mcli/v1\nkind: Pack\nname: {name}\nversion: {version}\nclass: org\n{extra}"
    );
    std::fs::write(dir.join("mcli-pack.yaml"), manifest).unwrap();
    std::fs::write(dir.join("org-config.yaml"), DOCUMENT).unwrap();
}

pub fn bundle(key: &SigningKey, name: &str, version: &str, expires: Option<u64>) -> Vec<u8> {
    let src = tempfile::tempdir().unwrap();
    org_tree(src.path(), name, version, "");
    let (bundle, _) = build(src.path()).unwrap();
    bundle.sign(key, expires).unwrap().to_bytes()
}

/// Version `version`, good for one day.
pub fn fresh(key: &SigningKey, version: &str) -> Vec<u8> {
    bundle(key, NAME, version, Some(NOW + DAY))
}

pub fn system_text(w: &World, key: &str, roles: &str, more: &str) -> String {
    format!(
        "bundle:\n  name: {NAME}\n  source: {}\n  required: true\n{more}\
         trust:\n  - identity: admin@test\n    key: \"{key}\"\n    roles: {roles}\n",
        w.path("orgrepo").display()
    )
}

/// Writes `text` as the system file, with the modes a root install would give.
pub fn install(w: &World, text: &str) {
    let file = w.path(FILE);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for dir in ["etc", "etc/mcli"] {
        chmod(&w.path(dir), 0o755);
    }
    let _ = std::fs::remove_file(&file);
    std::fs::write(&file, text).unwrap();
    chmod(&file, 0o644);
}

pub fn load_system(w: &World) -> Result<Option<SystemOrg>, SystemError> {
    SystemOrg::load_from(w.dir.path(), Path::new(FILE), me())
}

/// An installed system file trusting `key` for the organisation.
pub fn system(w: &World, key: &SigningKey, more: &str) -> SystemOrg {
    install(w, &system_text(w, &key.public_key(), "[org]", more));
    load_system(w).unwrap().unwrap()
}
