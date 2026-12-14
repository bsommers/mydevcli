use std::io::Write;
use std::time::Duration;

use clap::Subcommand;
use mcli_contracts::TelemetryEnvelope;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_telemetry::Config;
use serde_json::json;

const TAIL_POLL: Duration = Duration::from_millis(100);

#[derive(Subcommand)]
pub enum Action {
    /// Print the queued events, exactly as they would be sent
    Show {
        /// How many of the newest
        #[arg(long, default_value_t = 20)]
        last: usize,
        /// Print one JSON array instead of one event per line
        #[arg(long)]
        json: bool,
    },
    /// Stop sending; events are still recorded on this machine
    Off {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Follow events as they are written
    Tail {
        /// Print each event as JSON
        #[arg(long)]
        json: bool,
    },
}

pub fn run(env: &dyn Env, action: Action) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    match action {
        Action::Show { last, json } => show(&home, last, json),
        Action::Off { json } => off(&home, json),
        Action::Tail { json } => tail(&home, json),
    }
}

fn wire(envelope: &TelemetryEnvelope) -> Result<String, McliError> {
    serde_json::to_string(envelope).map_err(|e| McliError::new(ErrorCode::Io, e.to_string()))
}

fn show(home: &McliHome, last: usize, as_json: bool) -> Result<String, McliError> {
    let events = mcli_telemetry::pending(home, last)?;
    let lines = events.iter().map(wire).collect::<Result<Vec<_>, _>>()?;
    Ok(if as_json {
        format!("[{}]\n", lines.join(","))
    } else {
        lines.iter().map(|l| format!("{l}\n")).collect()
    })
}

fn off(home: &McliHome, as_json: bool) -> Result<String, McliError> {
    home.ensure()?;
    // An unreadable file must not keep export on.
    let config = Config {
        export: false,
        ..Config::load(home).unwrap_or_default()
    };
    Config::write(home, &config)?;
    Ok(if as_json {
        format!("{}\n", json!({ "export": false }))
    } else {
        "telemetry export is off; events are still recorded on this machine\n".into()
    })
}

/// Prints as it goes, until interrupted or the reader goes away.
fn tail(home: &McliHome, as_json: bool) -> Result<String, McliError> {
    let mut seen = mcli_telemetry::last_seq(home)?;
    let mut out = std::io::stdout();
    loop {
        for (seq, event) in mcli_telemetry::after(home, seen, 256)? {
            seen = seq;
            let line = if as_json {
                wire(&event)?
            } else {
                let outcome = event.metrics.as_ref().map_or_else(String::new, |m| {
                    format!(" {:?} {:.1}ms", m.decision, m.latency_ms).to_lowercase()
                });
                let kind = serde_json::to_value(event.event_type).unwrap_or_default();
                format!(
                    "{} {} {}{outcome}",
                    event.time,
                    kind.as_str().unwrap_or_default(),
                    event.actor.surface
                )
            };
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                return Ok(String::new());
            }
        }
        std::thread::sleep(TAIL_POLL);
    }
}
