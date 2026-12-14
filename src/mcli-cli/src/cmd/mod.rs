//! The command tree. Each plan adds its commands here.

mod agent;
mod paths;

use clap::{Parser, Subcommand};
use mcli_core::{Env, McliError};

#[derive(Parser)]
#[command(name = "mcli", bin_name = "mcli", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start, stop and inspect the local daemon
    Agent {
        #[command(subcommand)]
        action: agent::Action,
    },
    /// Show where mcli keeps its state
    Paths {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

impl Command {
    /// Returns what to print on stdout.
    pub fn run(self, env: &dyn Env) -> Result<String, McliError> {
        match self {
            Command::Agent { action } => agent::run(env, action),
            Command::Paths { json } => paths::run(env, json),
        }
    }
}
