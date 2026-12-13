use mcli_core::{Env, McliError, McliHome};

/// Read-only: resolves the layout without creating anything.
pub fn run(env: &dyn Env, json: bool) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    tracing::debug!(root = %home.root().display(), "resolved mcli home");
    let entries = [
        ("home", home.root().to_path_buf()),
        ("socket", home.socket()),
        ("cache_db", home.cache_db()),
        ("wal_db", home.wal_db()),
        ("bootstrap", home.bootstrap()),
    ];
    Ok(if json {
        let map: serde_json::Map<_, _> = entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string_lossy().into()))
            .collect();
        format!("{}\n", serde_json::Value::Object(map))
    } else {
        entries
            .iter()
            .map(|(k, v)| format!("{k:<10} {}\n", v.display()))
            .collect()
    })
}
