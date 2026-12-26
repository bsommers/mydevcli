//! Pack rules that a schema cannot express.

use std::collections::HashSet;

use serde_json::Value;

use crate::Fault;

/// A path that stays inside the pack on every platform.
fn contained(path: &str) -> bool {
    !path.starts_with('/')
        && !path.contains(['\\', '\0', ':'])
        && path.split('/').all(|part| part != "..")
}

pub(crate) fn check(pack: &Value) -> Vec<Fault> {
    let mut faults = Vec::new();
    // An org pack carries `org-config.yaml` and nothing that runs as a rule.
    if pack["class"] == "org" {
        for list in ["rules", "patterns"] {
            if pack[list].as_array().is_some_and(|a| !a.is_empty()) {
                faults.push(Fault::new(
                    format!("/{list}"),
                    format!("a pack of class org carries no {list}"),
                ));
            }
        }
    }
    for (list, path_keys) in [
        ("rules", &["source", "remediation"][..]),
        ("patterns", &["params", "files"][..]),
    ] {
        let mut ids = HashSet::new();
        for (i, item) in pack[list].as_array().into_iter().flatten().enumerate() {
            if let Some(id) = item["id"].as_str() {
                if !ids.insert(id) {
                    faults.push(Fault::new(
                        format!("/{list}/{i}/id"),
                        format!("duplicate id {id:?}"),
                    ));
                }
            }
            for key in path_keys {
                if item[*key].as_str().is_some_and(|p| !contained(p)) {
                    faults.push(Fault::new(
                        format!("/{list}/{i}/{key}"),
                        format!("{key} must be a relative path inside the pack"),
                    ));
                }
            }
        }
    }
    let mut servers = HashSet::new();
    for (i, binding) in pack["mcp_bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if let Some(id) = binding["server_id"].as_str() {
            if !servers.insert(id) {
                faults.push(Fault::new(
                    format!("/mcp_bindings/{i}/server_id"),
                    format!("duplicate server {id:?}"),
                ));
            }
        }
    }
    faults
}
