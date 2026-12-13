//! 01-TC-04: `McliHome::ensure` against a real filesystem.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use mcli_core::{Env, ErrorCode, McliHome};

struct HomeAt(String);

impl Env for HomeAt {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn home_at(path: &Path) -> McliHome {
    McliHome::resolve(&HomeAt(path.to_str().unwrap().into())).unwrap()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn creates_private_directories_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("nested/home");
    let home = home_at(&root);
    home.ensure().unwrap();
    home.ensure().unwrap();
    for dir in ["", "run", "cache", "telemetry"] {
        assert_eq!(mode(&root.join(dir)), 0o700, "{dir:?}");
    }
}

#[test]
fn tightens_readable_state_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("home");
    fs::create_dir_all(root.join("run")).unwrap();
    chmod(&root, 0o755);
    chmod(&root.join("run"), 0o755);
    home_at(&root).ensure().unwrap();
    assert_eq!(mode(&root.join("run")), 0o700);
    // The root may be a directory the user chose; its mode is left alone.
    assert_eq!(mode(&root), 0o755);
}

#[test]
fn refuses_directories_others_can_write() {
    for (target, bits) in [("", 0o777), ("", 0o770), ("run", 0o707)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("home");
        fs::create_dir_all(root.join(target)).unwrap();
        chmod(&root, 0o700);
        chmod(&root.join(target), bits);
        let err = home_at(&root).ensure().unwrap_err();
        assert_eq!(err.code, ErrorCode::Permission, "{target:?} {bits:o}");
        assert_eq!(mode(&root.join(target)), bits, "left as found");
    }
}

#[test]
fn refuses_a_file_where_a_directory_belongs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("home");
    fs::create_dir_all(&root).unwrap();
    chmod(&root, 0o700);
    fs::write(root.join("cache"), b"x").unwrap();
    assert_eq!(home_at(&root).ensure().unwrap_err().code, ErrorCode::Path);
}
