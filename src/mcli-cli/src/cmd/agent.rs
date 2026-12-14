use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use clap::Subcommand;
use mcli_agent::{client, daemon, lifecycle};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use serde_json::{json, Value};

const START_WAIT: Duration = Duration::from_secs(5);
/// Longer than the server's own drain.
const STOP_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(10);

#[derive(Subcommand)]
pub enum Action {
    /// Start the agent
    Start {
        /// Serve from this process until signalled
        #[arg(long)]
        foreground: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Stop the agent
    Stop {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Show whether the agent runs, and its health
    Status {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

pub fn run(env: &dyn Env, action: Action) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    match action {
        Action::Start { foreground, json } => start(&home, foreground, json),
        Action::Stop { json } => stop(&home, json),
        Action::Status { json } => status(&home, json),
    }
}

fn line(json: bool, value: Value, text: String) -> String {
    if json {
        format!("{value}\n")
    } else {
        format!("{text}\n")
    }
}

fn already(json: bool, pid: u32) -> String {
    line(
        json,
        json!({"started": false, "pid": pid}),
        format!("agent already running (pid {pid})"),
    )
}

fn start(home: &McliHome, foreground: bool, json: bool) -> Result<String, McliError> {
    if foreground {
        return Ok(if daemon::run(home)? {
            String::new()
        } else {
            already(json, lifecycle::running(home)?.unwrap_or_default())
        });
    }
    home.ensure()?;
    if let Some(pid) = lifecycle::running(home)? {
        return Ok(already(json, pid));
    }
    let mut child = spawn(home)?;
    let log = home.root().join("run/agent.log");
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("cannot start: {e}"));

    let deadline = Instant::now() + START_WAIT;
    while Instant::now() < deadline {
        if client::plumbing(home).is_ok() {
            let pid = lifecycle::running(home)?.unwrap_or_else(|| child.id());
            return Ok(line(
                json,
                json!({"started": true, "pid": pid}),
                format!("agent started (pid {pid})"),
            ));
        }
        // A child that lost the race to another daemon exits cleanly.
        if child.try_wait().map_err(io)?.is_some_and(|s| !s.success()) {
            break;
        }
        std::thread::sleep(POLL);
    }
    Err(
        McliError::new(ErrorCode::Unavailable, "the agent did not start")
            .hint(format!("see {}", log.display())),
    )
}

/// Start a daemon detached from this process: a hook must not wait for it, and
/// it must not inherit git's pipes or environment.
pub(crate) fn spawn(home: &McliHome) -> Result<Child, McliError> {
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("cannot start: {e}"));
    home.ensure()?;
    let stderr = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(home.root().join("run/agent.log"))
        .map_err(io)?;
    let mut command = Command::new(std::env::current_exe().map_err(io)?);
    command
        .args(["agent", "start", "--foreground"])
        .env("MCLI_HOME", home.root())
        .current_dir(home.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        // Its own group: a Ctrl-C in this terminal must not reach it.
        .process_group(0);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command.spawn().map_err(io)
}

fn stop(home: &McliHome, json: bool) -> Result<String, McliError> {
    if !lifecycle::stop(home)? {
        return Ok(line(
            json,
            json!({"stopped": false}),
            "agent was not running".into(),
        ));
    }
    let deadline = Instant::now() + STOP_WAIT;
    while lifecycle::running(home)?.is_some() {
        if Instant::now() >= deadline {
            return Err(McliError::new(
                ErrorCode::Io,
                "the agent did not stop in time",
            ));
        }
        std::thread::sleep(POLL);
    }
    Ok(line(json, json!({"stopped": true}), "agent stopped".into()))
}

fn status(home: &McliHome, json: bool) -> Result<String, McliError> {
    let Some(pid) = lifecycle::running(home)? else {
        return Err(
            McliError::new(ErrorCode::Unavailable, "the agent is not running")
                .hint("mcli agent start"),
        );
    };
    let components = client::plumbing(home)?;
    if json {
        return Ok(format!(
            "{}\n",
            json!({"running": true, "pid": pid, "components": components})
        ));
    }
    let mut out = format!("agent running (pid {pid})\n");
    for c in &components {
        let field = |key: &str| c[key].as_str().unwrap_or("-").to_string();
        out.push_str(&format!(
            "{:<16} {}\n",
            field("component_id"),
            field("status")
        ));
    }
    Ok(out)
}
