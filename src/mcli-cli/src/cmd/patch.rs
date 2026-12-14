//! `mcli patch apply`: apply a patch a hook offered and saved.

use clap::Subcommand;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_engine::patch::{apply, ApplyError};
use serde_json::json;

use crate::patches::{self, LoadError};
use crate::Outcome;

#[derive(Subcommand)]
pub enum Action {
    /// Apply a saved patch to the workspace it was made in
    Apply {
        /// The id the hook printed
        id: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

pub fn run(env: &dyn Env, action: Action) -> Result<Outcome, McliError> {
    let Action::Apply { id, json: as_json } = action;
    let home = McliHome::resolve(env)?;
    let saved = patches::load(&home, &id).map_err(|e| match e {
        LoadError::BadId => McliError::new(ErrorCode::Path, "not a patch id")
            .hint("use the id the hook printed: 16 hexadecimal digits"),
        LoadError::Missing => McliError::new(ErrorCode::Path, format!("there is no patch {id}"))
            .hint("only the newest patches are kept; run the hook again"),
        LoadError::Tampered => McliError::new(
            ErrorCode::Permission,
            format!("patch {id} was changed after it was saved; not applied"),
        )
        .hint("run the hook again"),
        LoadError::Io(e) => McliError::new(ErrorCode::Io, format!("patch {id}: {e}")),
    })?;
    let file = apply(saved.workspace_root.as_ref(), &saved.patch()).map_err(|e| {
        let (code, hint) = match e {
            ApplyError::BaseChanged => (
                ErrorCode::Io,
                "the file differs from what was checked (unstaged changes?); \
                 run the hook again or fix it by hand",
            ),
            ApplyError::Refused(_) => (
                ErrorCode::Permission,
                "only regular files inside the workspace are patched",
            ),
            ApplyError::Malformed(_) | ApplyError::Io(_) => (ErrorCode::Io, "run the hook again"),
        };
        McliError::new(code, format!("patch {id}: {e}")).hint(hint)
    })?;
    let file = file.to_string_lossy();
    Ok(Outcome::success(if as_json {
        format!("{}\n", json!({"id": id, "file": file}))
    } else {
        format!("patched {file}\nreview it, then `git add` it\n")
    }))
}
