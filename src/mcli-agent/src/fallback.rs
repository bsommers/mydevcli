//! `policy-fallback.json`: written by the daemon, read by a shim that cannot
//! reach it.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use mcli_core::{ErrorCode, McliError, McliHome};
use mcli_domain::fallback::{FailAction, FailPolicy};
use serde_json::{json, Value};

const MAX_BYTES: u64 = 1024 * 1024;

pub fn path(home: &McliHome) -> PathBuf {
    home.root().join("policy-fallback.json")
}

/// The default before the daemon has written anything; a file that is there but
/// unusable fails closed.
pub fn load(home: &McliHome) -> FailPolicy {
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path(home))
        .and_then(|file| file.take(MAX_BYTES).read_to_end(&mut bytes));
    match read {
        Err(e) if e.kind() == ErrorKind::NotFound => FailPolicy::default(),
        Err(_) => FailPolicy::closed(),
        Ok(_) => parse(&bytes).unwrap_or_else(FailPolicy::closed),
    }
}

fn parse(bytes: &[u8]) -> Option<FailPolicy> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value["api_version"] != "v1" {
        return None;
    }
    let classes = value["classes"].as_object()?.iter();
    let classes = classes
        .map(|(name, action)| match action.as_str() {
            Some("warn") => Some((name.clone(), FailAction::Warn)),
            Some("fail_closed") => Some((name.clone(), FailAction::FailClosed)),
            _ => None,
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    let workspaces = value["workspaces"].as_object()?.iter();
    let workspaces = workspaces
        .map(|(path, class)| Some((PathBuf::from(path), class.as_str()?.to_string())))
        .collect::<Option<BTreeMap<_, _>>>()?;
    Some(FailPolicy {
        classes,
        workspaces,
    })
}

/// Write the default policy unless one is there. No signed policy exists to
/// derive it from until plan 07.
pub fn write_default(home: &McliHome) -> Result<(), McliError> {
    let policy = FailPolicy::default();
    let classes: BTreeMap<_, _> = policy
        .classes
        .iter()
        .map(|(name, action)| match action {
            FailAction::Warn => (name, "warn"),
            FailAction::FailClosed => (name, "fail_closed"),
        })
        .collect();
    let body = json!({"api_version": "v1", "classes": classes, "workspaces": {}});
    let target = path(home);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&target)
        .and_then(|mut file| file.write_all(format!("{body:#}\n").as_bytes()));
    match written {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(McliError::new(
            ErrorCode::Io,
            format!("{}: {e}", target.display()),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back_and_damage_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        struct One(PathBuf);
        impl mcli_core::Env for One {
            fn var(&self, key: &str) -> Option<std::ffi::OsString> {
                (key == "MCLI_HOME").then(|| self.0.clone().into())
            }
        }
        let home = McliHome::resolve(&One(dir.path().into())).unwrap();
        assert_eq!(load(&home), FailPolicy::default());
        write_default(&home).unwrap();
        assert_eq!(load(&home), FailPolicy::default());
        for damaged in [
            "",
            "{",
            r#"{"api_version":"v1","classes":{"standard":"ignore"},"workspaces":{}}"#,
        ] {
            std::fs::write(path(&home), damaged).unwrap();
            assert_eq!(load(&home), FailPolicy::closed(), "{damaged}");
            // Never overwritten: someone has to see it.
            write_default(&home).unwrap();
            assert_eq!(load(&home), FailPolicy::closed());
        }
    }
}
