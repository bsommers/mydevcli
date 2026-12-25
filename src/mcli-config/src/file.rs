//! The local and repository documents on disk.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{flock, FlockOperation, OFlags};
use serde_json::{Map, Value};

use crate::{parse, Layer, Parsed};

/// In the mcli home.
pub const LOCAL_FILE: &str = "config.yaml";
/// In a repository; untrusted.
pub const REPO_FILE: &str = ".mcli.yaml";
/// Read on every hook, so it stays small.
const MAX_BYTES: u64 = 64 * 1024;
const FIELDS: [&str; 4] = ["mode", "on_unavailable", "bypassable", "downgradable"];

/// `None` when there is no file. Never waits on a FIFO or device. With `owned`,
/// the file must be this user's or root's and writable by no one else.
pub fn read(path: &Path, owned: bool) -> Result<Option<Vec<u8>>, String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits() as i32)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    let me = rustix::process::geteuid().as_raw();
    if owned && (meta.mode() & 0o022 != 0 || (meta.uid() != me && meta.uid() != 0)) {
        return Err("must be owned by you or root and not writable by others".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("over the {MAX_BYTES} byte limit"));
    }
    Ok(Some(bytes))
}

/// The repository's layer. `None` when it has no file.
pub fn repo(root: &Path) -> Option<Result<Parsed, String>> {
    match read(&root.join(REPO_FILE), false) {
        Ok(None) => None,
        Ok(Some(bytes)) => Some(parse(Layer::Repo, &bytes)),
        Err(why) => Some(Err(why)),
    }
}

/// Sets `rules.<id>.<field>` in the local file, or removes it when `value` is
/// `None`. `check` sees the new document before it is written and may refuse it.
/// Writers take turns; the file is replaced whole.
pub fn edit(
    path: &Path,
    key: &str,
    value: Option<Value>,
    check: impl FnOnce(&Parsed) -> Result<(), String>,
) -> Result<(), String> {
    let (id, field) = key
        .strip_prefix("rules.")
        .and_then(|k| k.rsplit_once('.'))
        .filter(|(id, field)| !id.is_empty() && FIELDS.contains(field))
        .ok_or_else(|| format!("a key is rules.<rule id>.<{}>", FIELDS.join("|")))?;
    let _turn = lock(path)?;
    let mut doc: Value = match read(path, true)? {
        Some(bytes) if !bytes.is_empty() => {
            parse(Layer::Local, &bytes)
                .map_err(|e| format!("{}: fix it first: {e}", path.display()))?;
            serde_norway::from_slice(&bytes).map_err(|e| e.to_string())?
        }
        _ => Value::Null,
    };
    if doc.is_null() {
        doc = Value::Object(Map::new());
    }
    let rules = object(&mut doc, "rules")?;
    let rule = object(rules, id)?;
    let fields = rule.as_object_mut().ok_or("not a mapping")?;
    match value {
        Some(value) => {
            fields.insert(field.into(), value);
        }
        None => {
            fields.remove(field);
        }
    }
    if rule.as_object().is_some_and(Map::is_empty) {
        rules.as_object_mut().ok_or("not a mapping")?.remove(id);
    }
    if rules.as_object().is_some_and(Map::is_empty) {
        doc.as_object_mut().ok_or("not a mapping")?.remove("rules");
    }
    let text = serde_norway::to_string(&doc).map_err(|e| e.to_string())?;
    check(&parse(Layer::Local, text.as_bytes())?)?;
    write(path, text.as_bytes())
}

/// Replaces the local file with a document that reads as configuration.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<Parsed, String> {
    let parsed = parse(Layer::Local, bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(format!("expected 1 to {MAX_BYTES} bytes"));
    }
    let _turn = lock(path)?;
    write(path, bytes)?;
    Ok(parsed)
}

/// The mapping at `key`, made if it is absent.
fn object<'a>(of: &'a mut Value, key: &str) -> Result<&'a mut Value, String> {
    let map = of.as_object_mut().ok_or("not a mapping")?;
    let child = map.entry(key).or_insert(Value::Null);
    if child.is_null() {
        *child = Value::Object(Map::new());
    }
    Ok(child)
}

fn lock(path: &Path) -> Result<fs::File, String> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))
        .map_err(|e| e.to_string())?;
    flock(&file, FlockOperation::LockExclusive).map_err(|e| e.to_string())?;
    Ok(file)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // Write through a link, rather than replacing it with a file.
    let path: PathBuf = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let aside = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&aside)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&aside, &path));
    if written.is_err() {
        let _ = fs::remove_file(&aside);
    }
    written.map_err(|e| format!("{}: {e}", path.display()))
}
