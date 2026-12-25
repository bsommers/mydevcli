//! Plan 08: the documents on disk.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use mcli_config::file::{edit, read, replace, repo};
use serde_json::json;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// 08-TC-07
#[test]
fn concurrent_sets_are_all_applied_and_the_file_stays_valid() {
    let dir = dir();
    let path = Arc::new(dir.path().join("config.yaml"));
    let writers: Vec<_> = (0..16)
        .map(|n| {
            let path = path.clone();
            std::thread::spawn(move || {
                let key = format!("rules.sec/r{n}.mode");
                edit(&path, &key, Some(json!("enforce")), |_| Ok(())).unwrap();
            })
        })
        .collect();
    writers.into_iter().for_each(|w| w.join().unwrap());
    let text = read(&path, true).unwrap().unwrap();
    let parsed = mcli_config::parse(mcli_config::Layer::Local, &text).unwrap();
    assert_eq!(parsed.doc.rules.len(), 16);
}

#[test]
fn unset_removes_the_key_and_leaves_a_readable_file() {
    let dir = dir();
    let path = dir.path().join("config.yaml");
    edit(&path, "rules.sec/a.mode", Some(json!("warn")), |_| Ok(())).unwrap();
    edit(&path, "rules.sec/a.mode", None, |_| Ok(())).unwrap();
    assert_eq!(read(&path, true).unwrap().unwrap(), b"{}\n");
}

#[test]
fn a_refused_or_wrong_edit_writes_nothing() {
    let dir = dir();
    let path = dir.path().join("config.yaml");
    let refuse = |_: &mcli_config::Parsed| Err("no".to_string());
    assert_eq!(
        edit(&path, "rules.sec/a.mode", Some(json!("off")), refuse),
        Err("no".into())
    );
    for (key, value) in [
        ("tags", json!("x")),
        ("rules.sec/a.command", json!("x")),
        ("rules.sec/a.mode", json!("strict")),
    ] {
        assert!(edit(&path, key, Some(value), |_| Ok(())).is_err(), "{key}");
    }
    assert!(replace(&path, b"rules: [").is_err());
    assert!(!path.exists());
}

#[test]
fn a_symlinked_file_is_written_through() {
    let dir = dir();
    let target = dir.path().join("dotfiles.yaml");
    let link = dir.path().join("config.yaml");
    std::fs::write(&target, "{}\n").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    edit(&link, "rules.sec/a.mode", Some(json!("warn")), |_| Ok(())).unwrap();
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert!(std::fs::read_to_string(&target).unwrap().contains("sec/a"));
}

#[test]
fn a_file_others_can_write_is_not_read_as_local() {
    let dir = dir();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, "{}\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(read(&path, true).is_err());
}

#[test]
fn a_fifo_or_a_huge_file_in_a_repository_neither_blocks_nor_loads() {
    let dir = dir();
    let path = dir.path().join(".mcli.yaml");
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    assert!(repo(dir.path()).unwrap().is_err());
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, vec![b'#'; 70_000]).unwrap();
    assert!(repo(dir.path()).unwrap().is_err());
    std::fs::remove_file(&path).unwrap();
    assert!(repo(dir.path()).is_none());
}
