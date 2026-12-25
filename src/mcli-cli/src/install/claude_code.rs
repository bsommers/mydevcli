//! Add our hooks to Claude Code's `settings.json` and our MCP server to its
//! `.claude.json` (user scope), leaving the rest as written.

use std::fmt;
use std::path::Path;

use mcli_core::McliError;
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{json, Value};

use super::{failed, read, Account, Change, Surface};
use crate::adapters::claude_code::NAME;

/// Seconds Claude Code waits for a hook.
const TIMEOUT: u64 = 10;
/// The events we hook, their phase, and the tools they apply to.
const EVENTS: [(&str, &str, Option<&str>); 2] = [
    ("PreToolUse", "pre", None),
    // Only writes: other results can be large and there is nothing to check.
    ("PostToolUse", "post", Some("Write|Edit")),
];

/// An object with its keys in order and its values as written.
struct Object<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Object<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries: Vec<(String, &RawValue)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, &RawValue>()? {
                    if entries.iter().any(|(k, _)| *k == key) {
                        return Err(A::Error::custom(format!("duplicate key {key:?}")));
                    }
                    entries.push((key, value));
                }
                Ok(Object(entries))
            }
        }
        d.deserialize_map(Entries)
    }
}

/// `members` as an object or array, `depth` levels in.
fn block(open: char, members: &[String], close: char, depth: usize) -> String {
    if members.is_empty() {
        return format!("{open}{close}");
    }
    let pad = "  ".repeat(depth + 1);
    let body = members.join(&format!(",\n{pad}"));
    format!("{open}\n{pad}{body}\n{}{close}", "  ".repeat(depth))
}

fn member(key: &str, value: &str) -> String {
    format!("{}: {value}", Value::from(key))
}

fn is_ours(handler: &Value) -> bool {
    let args = handler["args"].as_array();
    args.is_some_and(|args| {
        let prefix = format!("ai:{NAME}:");
        args.first().is_some_and(|a| a == "hook")
            && args
                .iter()
                .any(|a| a.as_str().is_some_and(|a| a.starts_with(&prefix)))
    })
}

/// A matcher group without our handlers; `None` if it had nothing else.
fn without_ours(group: &RawValue) -> Result<Option<String>, serde_json::Error> {
    let mut value: Value = serde_json::from_str(group.get())?;
    let Some(handlers) = value["hooks"].as_array_mut() else {
        return Ok(Some(group.get().to_string()));
    };
    let before = handlers.len();
    handlers.retain(|h| !is_ours(h));
    Ok(match handlers.len() {
        n if n == before => Some(group.get().to_string()),
        0 => None,
        _ => Some(value.to_string()),
    })
}

/// The settings with our hooks replaced by `add`, one group per event.
fn merge(text: &str, add: &[(&str, Value)]) -> Result<String, serde_json::Error> {
    let top: Object = serde_json::from_str(text)?;
    let hooks: Object = match top.0.iter().find(|(k, _)| k == "hooks") {
        Some((_, raw)) => serde_json::from_str(raw.get())?,
        None => Object(Vec::new()),
    };
    let mut events = Vec::new();
    let names = hooks.0.iter().map(|(k, _)| k.as_str());
    let new = add
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !hooks.0.iter().any(|(have, _)| have == k));
    for name in names.chain(new) {
        let existing: Vec<&RawValue> = match hooks.0.iter().find(|(k, _)| k == name) {
            Some((_, raw)) => serde_json::from_str(raw.get())?,
            None => Vec::new(),
        };
        let mut groups = Vec::new();
        for group in &existing {
            groups.extend(without_ours(group)?);
        }
        let removed = groups.len() < existing.len();
        if let Some((_, group)) = add.iter().find(|(k, _)| *k == name) {
            groups.push(group.to_string());
        }
        // An event that held only our hook goes with it.
        if !(groups.is_empty() && removed) {
            events.push(member(name, &block('[', &groups, ']', 2)));
        }
    }
    let hooks_text = block('{', &events, '}', 1);
    let mut members = Vec::new();
    let mut placed = false;
    for (key, raw) in &top.0 {
        if key == "hooks" {
            placed = true;
            if !events.is_empty() {
                members.push(member(key, &hooks_text));
            }
        } else {
            members.push(member(key, raw.get()));
        }
    }
    if !placed && !events.is_empty() {
        members.push(member("hooks", &hooks_text));
    }
    Ok(format!("{}\n", block('{', &members, '}', 0)))
}

/// Our server's name in `mcpServers`, and so the prefix of its tools.
const SERVER: &str = "mcli";

/// Exactly what we write, whichever `mcli` and home it names. Anything else
/// under our name is the person's own, and stays.
fn is_our_server(entry: &Value) -> bool {
    let named = entry["command"]
        .as_str()
        .is_some_and(|c| Path::new(c).file_name().is_some_and(|n| n == SERVER));
    let args = entry["args"].as_array();
    named
        && args
            .is_some_and(|a| a.len() == 4 && a[0] == "mcp" && a[1] == "serve" && a[2] == "--home")
        && entry.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(&**k, "type" | "command" | "args" | "env"))
                && o.get("env").is_none_or(|e| *e == json!({}))
        })
}

/// The file with our server set to `add`, or removed. `None`: theirs is there.
fn merge_server(text: &str, add: Option<&Value>) -> Result<Option<String>, serde_json::Error> {
    let top: Object = serde_json::from_str(text)?;
    let servers: Object = match top.0.iter().find(|(k, _)| k == "mcpServers") {
        Some((_, raw)) => serde_json::from_str(raw.get())?,
        None => Object(Vec::new()),
    };
    let mut entries = Vec::new();
    let (mut found, mut removed) = (false, false);
    for (name, raw) in &servers.0 {
        if name != SERVER {
            entries.push(member(name, raw.get()));
            continue;
        }
        let have: Value = serde_json::from_str(raw.get())?;
        if !is_our_server(&have) {
            return Ok(None);
        }
        found = true;
        match add {
            // As written, if it already says the same.
            Some(want) if *want == have => entries.push(member(name, raw.get())),
            Some(want) => entries.push(member(name, &want.to_string())),
            None => removed = true,
        }
    }
    if let (Some(want), false) = (add, found) {
        entries.push(member(SERVER, &want.to_string()));
    }
    let servers_text = block('{', &entries, '}', 1);
    let mut members = Vec::new();
    let mut placed = false;
    for (key, raw) in &top.0 {
        if key == "mcpServers" {
            placed = true;
            // A list that held only our server goes with it.
            if !(entries.is_empty() && removed) {
                members.push(member(key, &servers_text));
            }
        } else {
            members.push(member(key, raw.get()));
        }
    }
    if !placed && !entries.is_empty() {
        members.push(member("mcpServers", &servers_text));
    }
    Ok(Some(format!("{}\n", block('{', &members, '}', 0))))
}

fn text_of(path: &Path) -> Result<String, McliError> {
    let bytes = read(path)?.unwrap_or_else(|| b"{}".to_vec());
    String::from_utf8(bytes).map_err(|_| unusable(path, "not UTF-8".into()))
}

fn unusable(path: &Path, why: String) -> McliError {
    failed(format!("{}: {why}; left untouched", path.display()))
        .hint("repair the file, then run mcli bootstrap again")
}

fn server_entry(account: &Account) -> Value {
    json!({
        "type": "stdio",
        "command": account.exe,
        "args": ["mcp", "serve", "--home", account.home.root()],
    })
}

/// The MCP registration to write; `None` if a server of theirs has our name.
pub fn plan_mcp(account: &Account) -> Result<Option<Change>, McliError> {
    let path = account.claude_json.clone();
    let merged = merge_server(&text_of(&path)?, Some(&server_entry(account)))
        .map_err(|e| unusable(&path, e.to_string()))?;
    Ok(merged.map(|text| Change {
        surface: Surface::ClaudeCodeMcp,
        contents: text.into_bytes(),
        path,
        mode: 0o600,
    }))
}

/// Remove our server from a file that has been edited since we wrote it.
pub fn strip_mcp(path: &Path) -> Result<(), McliError> {
    let merged = merge_server(&text_of(path)?, None).map_err(|e| unusable(path, e.to_string()))?;
    match merged {
        Some(text) => super::replace(path, text.as_bytes(), 0o600),
        None => Ok(()),
    }
}

fn merged(path: &Path, add: &[(&str, Value)]) -> Result<String, McliError> {
    let unusable = |why: String| {
        failed(format!("{}: {why}; left untouched", path.display()))
            .hint("repair the file, then run mcli bootstrap again")
    };
    let bytes = read(path)?.unwrap_or_else(|| b"{}".to_vec());
    let text = String::from_utf8(bytes).map_err(|_| unusable("not UTF-8".into()))?;
    merge(&text, add).map_err(|e| unusable(e.to_string()))
}

/// The matcher group we register for one event.
fn group(account: &Account, phase: &str, matcher: Option<&str>, fail_closed: bool) -> Value {
    let mut handler = json!({
        "type": "command",
        "command": account.exe,
        "args": ["hook", "--home", account.home.root(), format!("ai:{NAME}:{phase}")],
        "timeout": TIMEOUT,
    });
    // Claude Code lets a hook that crashes or times out pass unless told not to.
    if fail_closed && phase == "pre" {
        handler["onFailure"] = "block".into();
    }
    let mut group = json!({ "hooks": [handler] });
    if let Some(matcher) = matcher {
        group["matcher"] = matcher.into();
    }
    group
}

pub fn plan(account: &Account, fail_closed: bool) -> Result<Change, McliError> {
    let add: Vec<(&str, Value)> = EVENTS
        .iter()
        .map(|(event, phase, matcher)| (*event, group(account, phase, *matcher, fail_closed)))
        .collect();
    let path = account.settings();
    Ok(Change {
        surface: Surface::ClaudeCode,
        contents: merged(&path, &add)?.into_bytes(),
        path,
        mode: 0o600,
    })
}

/// Remove our hooks from a file that has been edited since we wrote it.
pub fn strip(path: &Path) -> Result<(), McliError> {
    let text = merged(path, &[])?;
    super::replace(path, text.as_bytes(), 0o600)
}

/// What is wrong with the installed hooks, if anything.
pub fn problem(account: &Account, fail_closed: bool) -> Result<Option<String>, McliError> {
    let path = account.settings();
    let bytes = read(&path)?.unwrap_or_default();
    let Ok(settings) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(Some(format!("{} is missing or not JSON", path.display())));
    };
    if settings["disableAllHooks"] == true {
        return Ok(Some(format!(
            "remove disableAllHooks from {}",
            path.display()
        )));
    }
    for (event, phase, matcher) in EVENTS {
        let want = group(account, phase, matcher, fail_closed);
        let there = settings["hooks"][event]
            .as_array()
            .is_some_and(|groups| groups.contains(&want));
        if !there {
            return Ok(Some(format!(
                "the {event} hook is missing or out of date in {}",
                path.display()
            )));
        }
    }
    let registered: Value = read(&account.claude_json)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let entry = &registered["mcpServers"][SERVER];
    // A server of theirs under our name is their choice, not a fault.
    if entry.is_null() || (is_our_server(entry) && entry["command"] != json!(account.exe)) {
        return Ok(Some(format!(
            "the MCP server is missing or out of date in {}",
            account.claude_json.display()
        )));
    }
    Ok(None)
}
