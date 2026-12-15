//! Pattern injection (plan 09): scaffold files from a pattern of an installed,
//! verified pack into a workspace. `mcli pattern inject`, the daemon's
//! `/v1/patterns/inject` and the MCP server share it.
//!
//! [`Catalog::inject`] makes a [`Plan`] and writes nothing; [`Plan::apply`]
//! writes every file and `mcli.lock`, or nothing, and only once the caller's
//! policy has allowed every file. Pack contents and parameter
//! values are untrusted: sizes are bounded and no path leaves the target
//! directory, the workspace, or enters `.git`, `mcli.lock` or assistant, CI or
//! editor configuration.

mod apply;
mod catalog;
mod paths;
mod render;

use std::fmt;

pub use apply::{Action, Applied, Plan, PlannedFile, WrittenFile};
pub use catalog::{Catalog, ParamSpec, PatternInfo};
pub use paths::{too_wide, workspace_root};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// No installed pack has the pattern.
    NotFound,
    /// The parameters, a path or the pattern itself is refused.
    Invalid,
    /// A file differs from the pattern; only `force` overwrites it.
    Conflict,
    /// The policy refuses a file; `force` does not change that.
    Denied,
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectError {
    pub kind: ErrorKind,
    pub message: String,
}

impl fmt::Display for InjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Names come from packs and callers.
        for c in self.message.chars() {
            match c.is_control() {
                true => f.write_str("?")?,
                false => write!(f, "{c}")?,
            }
        }
        Ok(())
    }
}

impl std::error::Error for InjectError {}

fn invalid(message: impl Into<String>) -> InjectError {
    InjectError {
        kind: ErrorKind::Invalid,
        message: message.into(),
    }
}

fn io(what: &str, e: impl fmt::Display) -> InjectError {
    InjectError {
        kind: ErrorKind::Io,
        message: format!("{what}: {e}"),
    }
}
