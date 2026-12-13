use std::io::Write;
use std::process::ExitCode;

use mcli_core::SystemEnv;

fn main() -> ExitCode {
    mcli_cli::log::init(&SystemEnv);
    let out = mcli_cli::run(std::env::args_os(), &SystemEnv);
    // A closed pipe (`mcli paths | head -1`) must not panic.
    let _ = std::io::stdout().write_all(out.stdout.as_bytes());
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    ExitCode::from(out.code)
}
