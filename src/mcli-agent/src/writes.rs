//! The judgement a pattern's file gets before it is written: the one an
//! assistant's own write of it would get.

use std::io::Read;
use std::path::Path;

use mcli_contracts::{Actor, HookEvalRequest, HookEvalResponse, Payload, Trigger};
use mcli_core::{Decision, McliHome};
use mcli_domain::fallback::unchecked;

use crate::client::{self, Failure};
use crate::fallback;

/// A request id and a W3C trace id.
pub fn ids() -> (String, String) {
    let mut bytes = [0u8; 32];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    if read.is_err() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = now.map_or(0, |d| d.as_nanos()) ^ u128::from(std::process::id());
        bytes[..16].copy_from_slice(&seed.to_le_bytes());
        bytes[16..].copy_from_slice(&seed.to_be_bytes());
    }
    let hex = |part: &[u8]| part.iter().map(|b| format!("{b:02x}")).collect::<String>();
    (hex(&bytes[..16]), hex(&bytes[16..]))
}

/// A client names itself; a name the API would refuse must not leave the file
/// unchecked.
fn surface_name(name: &str) -> String {
    let allowed = |c: char| match c.to_ascii_lowercase() {
        c @ ('a'..='z' | '0'..='9' | '_' | '.' | '-') => c,
        _ => '-',
    };
    let name: String = name.chars().take(64).map(allowed).collect();
    match name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        true => name,
        false => "unknown".into(),
    }
}

/// The request for an assistant writing `content` to `path` under `root`.
fn request(root: &Path, surface: &str, path: &str, content: &str) -> HookEvalRequest {
    let (request_id, trace_id) = ids();
    HookEvalRequest {
        api_version: "v1".into(),
        request_id,
        trace_id,
        trigger: Trigger::PreToolUse,
        workspace_root: root.to_string_lossy().into_owned(),
        actor: Actor {
            surface: surface_name(surface),
            surface_version: String::new(),
            session_id: None,
        },
        payload: Payload::FileWrite {
            path: path.into(),
            content: content.into(),
        },
    }
}

/// Asks the daemon, starting it if nothing answers.
pub fn ask(
    home: &McliHome,
    start: &dyn Fn(),
    request: &HookEvalRequest,
) -> Result<HookEvalResponse, Failure> {
    match client::evaluate(home, request) {
        Err(Failure::Unreachable(_)) => {
            start();
            client::evaluate(home, request)
        }
        answer => answer,
    }
}

/// Where one injection's files are judged.
pub struct Judge<'a> {
    pub home: &'a McliHome,
    /// The workspace the files go into.
    pub root: &'a Path,
    pub surface: &'a str,
}

impl Judge<'_> {
    /// Refuses `path` unless it is allowed. With no verdict the fail policy
    /// decides, as for a hook. What was not checked or recorded is added to
    /// `degraded`.
    pub fn judge(
        &self,
        path: &str,
        content: &[u8],
        evaluate: impl FnOnce(&HookEvalRequest) -> Result<HookEvalResponse, Failure>,
        degraded: &mut Vec<String>,
    ) -> Result<(), String> {
        let unjudged = |why: &str| unchecked(fallback::load(self.home).action(self.root), why);
        let response = match std::str::from_utf8(content) {
            Ok(text) => evaluate(&request(self.root, self.surface, path, text))
                .unwrap_or_else(|why| unjudged(&why.to_string())),
            Err(_) => unjudged("the file is not text"),
        };
        for what in &response.degraded {
            if !degraded.contains(what) {
                degraded.push(what.clone());
            }
        }
        // As a hook does: anything but `allow` stops the write.
        if response.decision == Decision::Allow {
            return Ok(());
        }
        let findings: Vec<String> = response
            .findings
            .iter()
            .map(|f| format!("{}: {}", f.rule_id, f.message))
            .collect();
        Err(format!(
            "mcli did not allow {path}, so nothing was written; {}",
            findings.join("; ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_client_name_makes_a_valid_surface() {
        for (name, surface) in [
            ("claude-code", "claude-code"),
            ("Claude Code", "claude-code"),
            ("", "unknown"),
            ("-x", "unknown"),
        ] {
            assert_eq!(surface_name(name), surface, "{name}");
        }
    }
}
