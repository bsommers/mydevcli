//! `mcli` command-line frame: parse arguments, run a command, report an [`Outcome`].

pub mod adapters;
mod cmd;
mod hook;
mod install;
pub mod log;
mod patches;

use std::ffi::OsString;

use clap::Parser;
use mcli_core::{Env, ErrorCode};

/// What one invocation prints and how it exits.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

/// Process exit codes.
pub mod exit {
    pub const OK: u8 = 0;
    pub const FAILED: u8 = 1;
    pub const USAGE: u8 = 2;
    pub const UNAVAILABLE: u8 = 3;
}

impl Outcome {
    fn success(stdout: String) -> Self {
        Self {
            code: exit::OK,
            stdout,
            stderr: String::new(),
        }
    }

    fn failure(code: u8, stderr: String) -> Self {
        Self {
            code,
            stdout: String::new(),
            stderr,
        }
    }
}

/// Evaluate `args`, which start with the program name.
pub fn run(args: impl IntoIterator<Item = OsString>, env: &dyn Env) -> Outcome {
    match cmd::Cli::try_parse_from(args) {
        Ok(cli) => match cli.command.run(env) {
            Ok(outcome) => outcome,
            Err(e) => {
                let code = match e.code {
                    ErrorCode::Unavailable => exit::UNAVAILABLE,
                    _ => exit::FAILED,
                };
                Outcome::failure(code, format!("error: {e}\n"))
            }
        },
        // `--help` and `--version` arrive as clap "errors" meant for stdout.
        Err(e) if !e.use_stderr() => Outcome::success(e.render().to_string()),
        Err(e) => Outcome::failure(exit::USAGE, usage_error(e)),
    }
}

/// Some clap errors, such as non-UTF-8 input, omit the usage line.
fn usage_error(e: clap::Error) -> String {
    let mut text = e.render().to_string();
    if !text.contains("Usage") {
        use clap::CommandFactory;
        text.push_str(&format!("\n{}\n", cmd::Cli::command().render_usage()));
    }
    text
}
