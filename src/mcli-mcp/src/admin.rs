//! `mcli_admin_*`: what `mcli config` does, narrowed. An assistant can see the
//! rules and make one stricter, never less strict than it is now, whichever
//! layer made it so (G3). There is no unset and no apply.

use std::fmt::Write;
use std::path::Path;

use mcli_agent::client::{self, Failure};
use mcli_core::McliHome;
use serde_json::{json, Value};

fn encode(text: &str) -> String {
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

fn ask(
    home: &McliHome,
    start_agent: &dyn Fn(),
    method: &str,
    target: &str,
    body: &[u8],
) -> Result<Value, String> {
    let answer = match client::config(home, method, target, body) {
        Err(Failure::Unreachable(_)) => {
            start_agent();
            client::config(home, method, target, body)
        }
        answer => answer,
    };
    answer.map_err(|why| match why {
        Failure::Refused(why) => why,
        Failure::Unreachable(why) => format!("the agent did not answer: {why}"),
    })
}

/// The effective configuration. Blocks.
pub(crate) fn explain(
    home: &McliHome,
    start_agent: &dyn Fn(),
    workspace: &Path,
) -> Result<Value, String> {
    let target = format!(
        "/v1/config?workspace={}",
        encode(&workspace.to_string_lossy())
    );
    ask(home, start_agent, "GET", &target, b"")
}

/// Higher is stricter. `None` for a value the field does not take.
fn strictness(field: &str, value: &Value) -> Option<u8> {
    let order: &[&str] = match field {
        "mode" => &["off", "shadow", "warn", "enforce"],
        "on_unavailable" => &["skip", "warn", "use_cached", "fail_closed"],
        "bypassable" | "downgradable" => return value.as_bool().map(|b| u8::from(!b)),
        _ => return None,
    };
    let value = value.as_str()?;
    order.iter().position(|v| *v == value).map(|i| i as u8)
}

/// Sets one local value, if it loosens nothing. Blocks.
pub(crate) fn set(
    home: &McliHome,
    start_agent: &dyn Fn(),
    workspace: &Path,
    key: &str,
    value: Value,
) -> Result<Value, String> {
    let (id, field) = key
        .strip_prefix("rules.")
        .and_then(|k| k.rsplit_once('.'))
        .ok_or("the key is rules.<rule id>.<field>")?;
    let config = explain(home, start_agent, workspace)?;
    let have = config["rules"]
        .get(id)
        .and_then(|rule| strictness(field, rule.get(field)?))
        .ok_or("no such setting")?;
    let want = strictness(field, &value).ok_or("not a value of this setting")?;
    if want < have {
        return Err("this would loosen the rule; an assistant can only tighten".into());
    }
    let target = format!("/v1/config/local/{}", encode(key));
    let body = json!({ "value": value }).to_string();
    ask(home, start_agent, "PUT", &target, body.as_bytes())
}
