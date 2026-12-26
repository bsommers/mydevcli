//! `mcli mcp serve` (plan 09). Stdout carries the protocol and nothing else.

use std::path::PathBuf;

use clap::Subcommand;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_mcp::Config;

use crate::hook;

#[derive(Subcommand)]
pub enum Action {
    /// Serve the workspace around the current directory on stdin and stdout
    Serve {
        /// Also offer the tools that tighten the configuration
        #[arg(long)]
        admin: bool,
        /// The mcli home the server was registered for
        #[arg(long)]
        home: Option<PathBuf>,
    },
}

pub(crate) fn run(env: &dyn Env, action: Action) -> Result<String, McliError> {
    let Action::Serve { admin, home } = action;
    let home = McliHome::resolve(&hook::Pinned(home.as_deref(), env))?;
    home.ensure()?;
    let cwd = std::env::current_dir()
        .map_err(|e| McliError::new(ErrorCode::Path, format!("current directory: {e}")))?;
    let mut config = Config::new(home.clone(), cwd);
    config.user_home = env.var("HOME").map(PathBuf::from);
    config.admin = admin;
    config.start_agent = Box::new(move || hook::start(&home));
    // The approved servers come from the daemon, which alone reads the
    // organisation bundle (ADR 0008); none is ever read from a repository or a
    // local file.
    mcli_mcp::run_stdio(config).map_err(|e| McliError::new(ErrorCode::Io, e.to_string()))?;
    Ok(String::new())
}
