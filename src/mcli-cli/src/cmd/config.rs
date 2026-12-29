//! `mcli config` (plan 08). Reads and `set` go through the agent, which knows the
//! installed rules; `apply` and `validate` work on the files alone.

use std::fmt::Write;
use std::path::PathBuf;

use clap::Subcommand;
use mcli_agent::client::{self, Failure};
use mcli_config::file::{self, LOCAL_FILE};
use mcli_config::{Layer, Parsed};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use serde_json::{json, Value};

use crate::hook;

#[derive(Subcommand)]
pub enum Action {
    /// Show the rules in force, or one value
    Get {
        /// rules.<rule id>.<field>
        key: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show which layer set each value, and what was refused
    Explain {
        #[arg(long)]
        json: bool,
    },
    /// Make a rule stricter on this machine
    Set {
        /// Required: only the local layer can be written
        #[arg(long, required = true)]
        local: bool,
        /// rules.<rule id>.<mode|on_unavailable|bypassable|downgradable>
        key: String,
        value: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove a local value
    Unset {
        key: String,
        #[arg(long)]
        json: bool,
    },
    /// Replace the local file
    Apply {
        #[arg(short, long)]
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Check a file, by default the local one
    Validate {
        #[arg(short, long)]
        file: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

fn failed(message: impl Into<String>) -> McliError {
    McliError::new(ErrorCode::Environment, message)
}

pub(super) fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// One request, starting the agent if nothing answers.
pub(super) fn ask(
    home: &McliHome,
    method: &str,
    target: &str,
    body: &[u8],
) -> Result<Value, McliError> {
    request(home, method, target, body).map_err(|why| match why {
        Failure::Refused(why) => failed(why),
        Failure::Unreachable(why) => failed(format!("the agent did not answer: {why}")),
    })
}

/// As [`ask`], saying how it failed.
pub(super) fn request(
    home: &McliHome,
    method: &str,
    target: &str,
    body: &[u8],
) -> Result<Value, Failure> {
    match client::config(home, method, target, body) {
        Err(Failure::Unreachable(_)) => {
            hook::start(home);
            client::config(home, method, target, body)
        }
        answer => answer,
    }
}

/// The effective configuration, for the repository around the current directory.
fn effective(home: &McliHome) -> Result<Value, McliError> {
    let cwd = std::env::current_dir().map_err(|e| failed(e.to_string()))?;
    let root = hook::worktree(&cwd);
    let target = format!("/v1/config?workspace={}", encode(&root.to_string_lossy()));
    ask(home, "GET", &target, b"")
}

fn clean(value: &Value) -> String {
    let text = value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned);
    text.chars().filter(|c| !c.is_control()).collect()
}

fn table(config: &Value, explain: bool) -> String {
    let mut out = String::new();
    for (id, rule) in config["rules"].as_object().into_iter().flatten() {
        let _ = write!(out, "{id}:");
        for field in ["mode", "on_unavailable", "bypassable", "downgradable"] {
            let _ = write!(out, " {field}={}", clean(&rule[field]));
            if let Some(layer) = rule["set_by"][field].as_str().filter(|_| explain) {
                let _ = write!(out, " (set by {layer})");
            }
        }
        out.push('\n');
    }
    if explain {
        for r in config["rejected"].as_array().into_iter().flatten() {
            let _ = writeln!(
                out,
                "refused from {}: {}: {}",
                clean(&r["layer"]),
                clean(&r["key"]),
                clean(&r["reason"])
            );
        }
    }
    if !config["error"].is_null() {
        let _ = writeln!(out, "not in force: {}", clean(&config["error"]));
    }
    out
}

fn value_of(config: &Value, key: &str) -> Result<Value, McliError> {
    key.strip_prefix("rules.")
        .and_then(|k| k.rsplit_once('.'))
        .and_then(|(id, field)| config["rules"].get(id)?.get(field))
        .cloned()
        .ok_or_else(|| failed(format!("no such setting: {}", key.escape_debug())))
}

fn report(parsed: &Parsed, json: bool) -> String {
    let refused: Vec<&str> = parsed.refused.iter().map(|r| r.key.as_str()).collect();
    if json {
        return format!("{}\n", json!({ "valid": true, "ignored": refused }));
    }
    match refused.is_empty() {
        true => "valid\n".into(),
        false => format!("valid; ignored: {}\n", refused.join(", ")),
    }
}

pub(crate) fn run(env: &dyn Env, action: Action) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    let local = home.root().join(LOCAL_FILE);
    let read = |path: &std::path::Path| {
        file::read(path, false)
            .and_then(|b| b.ok_or_else(|| "no such file".to_string()))
            .map_err(|why| failed(format!("{}: {why}", path.display())))
    };
    let path = |key: &str| format!("/v1/config/local/{}", encode(key));
    let changed = |config: Value, json: bool, text: &str| match json {
        true => format!("{config}\n"),
        false => format!("{text}\n"),
    };
    Ok(match action {
        Action::Get { key, json } => {
            let config = effective(&home)?;
            match key {
                Some(key) => {
                    let value = value_of(&config, &key)?;
                    match json {
                        true => format!("{}\n", json!({ "key": key, "value": value })),
                        false => format!("{}\n", clean(&value)),
                    }
                }
                None if json => format!("{config}\n"),
                None => table(&config, false),
            }
        }
        Action::Explain { json } => {
            let config = effective(&home)?;
            match json {
                true => format!("{config}\n"),
                false => table(&config, true),
            }
        }
        Action::Set {
            local: _,
            key,
            value,
            json,
        } => {
            let value = serde_json::from_str(&value).unwrap_or(Value::String(value));
            let body = json!({ "value": value }).to_string();
            let config = ask(&home, "PUT", &path(&key), body.as_bytes())?;
            changed(config, json, "set")
        }
        Action::Unset { key, json } => {
            let config = ask(&home, "DELETE", &path(&key), b"")?;
            changed(config, json, "unset")
        }
        Action::Apply { file: from, json } => {
            home.ensure()?;
            let parsed = file::replace(&local, &read(&from)?).map_err(failed)?;
            report(&parsed, json)
        }
        Action::Validate { file: from, json } => {
            let from = from.unwrap_or_else(|| local.clone());
            let parsed = mcli_config::parse(Layer::Local, &read(&from)?)
                .map_err(|why| failed(format!("{}: {why}", from.display())))?;
            report(&parsed, json)
        }
    })
}
