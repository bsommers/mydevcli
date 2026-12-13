//! 01-TC-05: symlinks that lead to another user's directory are refused.

use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

use mcli_core::{Env, ErrorCode, McliHome};

struct HomeAt(String);

impl Env for HomeAt {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

/// A directory owned by someone else, or `None` when we are its owner (root).
fn foreign_dir() -> Option<&'static str> {
    let ours = tempfile::tempdir().unwrap();
    let me = fs::metadata(ours.path()).unwrap().uid();
    (fs::metadata("/usr").unwrap().uid() != me).then_some("/usr")
}

#[test]
fn refuses_a_symlinked_root_or_subdirectory_owned_by_another_user() {
    let Some(foreign) = foreign_dir() else {
        eprintln!("skipped: running as the owner of /usr");
        return;
    };
    for link in ["home", "home/run"] {
        let tmp = tempfile::tempdir().unwrap();
        if let Some((parent, _)) = link.split_once('/') {
            let parent = tmp.path().join(parent);
            fs::create_dir(&parent).unwrap();
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        }
        symlink(foreign, tmp.path().join(link)).unwrap();
        let root = tmp.path().join("home").to_str().unwrap().to_string();
        let err = McliHome::resolve(&HomeAt(root))
            .unwrap()
            .ensure()
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Permission, "{link}");
    }
}

#[test]
fn refuses_a_dangling_symlink() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("home");
    symlink(tmp.path().join("gone"), &root).unwrap();
    let env = HomeAt(root.to_str().unwrap().into());
    let err = McliHome::resolve(&env).unwrap().ensure().unwrap_err();
    assert_eq!(err.code, ErrorCode::Path);
    assert!(!tmp.path().join("gone").exists());
}
