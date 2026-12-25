//! `mcli pattern inject` (plan 09). The files are written here, so that only a
//! person at the command line can `--force`; the agent is then told, and records
//! what happened.

use std::fmt::Write;
use std::time::SystemTime;

use clap::Subcommand;
use mcli_agent::client::{self, Failure};
use mcli_agent::lineage::{self, InjectionRecord};
use mcli_agent::writes::{self, Judge};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_inject::{workspace_root, Catalog, ErrorKind, InjectError};
use serde_json::{json, Map, Value};

use crate::hook;

#[derive(Subcommand)]
pub enum Action {
    /// Write a pattern's files into this repository and record it in mcli.lock
    Inject {
        /// The pattern id, from an installed pack
        id: String,
        /// Where the files go, inside this repository
        #[arg(long, default_value = ".")]
        target_dir: String,
        /// name=value; repeat for each parameter
        #[arg(long = "param")]
        params: Vec<String>,
        /// Show what would change
        #[arg(long)]
        dry_run: bool,
        /// Replace files that differ from the pattern
        #[arg(long)]
        force: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

fn failed(e: InjectError) -> McliError {
    let code = match e.kind {
        ErrorKind::Io => ErrorCode::Io,
        ErrorKind::NotFound => ErrorCode::Environment,
        ErrorKind::Invalid | ErrorKind::Conflict => ErrorCode::Path,
        ErrorKind::Denied => ErrorCode::Permission,
    };
    let error = McliError::new(code, e.to_string());
    match e.kind {
        ErrorKind::Conflict => error.hint("--dry-run shows what differs; --force replaces it"),
        ErrorKind::NotFound => error.hint("mcli sync installs the configured packs"),
        ErrorKind::Denied => error.hint("--force does not skip the rules"),
        _ => error,
    }
}

fn parameters(pairs: &[String]) -> Result<Map<String, Value>, McliError> {
    let mut out = Map::new();
    for pair in pairs {
        let added = pair
            .split_once('=')
            .is_some_and(|(name, value)| out.insert(name.into(), value.into()).is_none());
        if !added {
            return Err(McliError::new(
                ErrorCode::Environment,
                "--param takes name=value, once for each name",
            ));
        }
    }
    Ok(out)
}

/// Returns what could not be recorded.
fn record(home: &McliHome, record: &InjectionRecord) -> Vec<String> {
    let answer = match client::record_injection(home, record) {
        Err(Failure::Unreachable(_)) => {
            hook::start(home);
            client::record_injection(home, record)
        }
        answer => answer,
    };
    answer.unwrap_or_else(|_| {
        lineage::note_missed(home, 1);
        vec!["lineage".into(), "telemetry".into()]
    })
}

pub(crate) fn run(env: &dyn Env, action: Action) -> Result<String, McliError> {
    let Action::Inject {
        id,
        target_dir,
        params,
        dry_run,
        force,
        json,
    } = action;
    let params = parameters(&params)?;
    let home = McliHome::resolve(env)?;
    home.ensure()?;
    let path = |why: String| McliError::new(ErrorCode::Path, why);
    let cwd = std::env::current_dir().map_err(|e| path(format!("current directory: {e}")))?;
    let root = workspace_root(&cwd).unwrap_or_else(|| cwd.clone());
    // An empty target stays empty, and is refused.
    let target = match target_dir.is_empty() {
        true => target_dir,
        false => cwd
            .join(&target_dir)
            .into_os_string()
            .into_string()
            .map_err(|_| path("the target directory is not UTF-8".into()))?,
    };

    let catalog = Catalog::load(home.root(), SystemTime::now()).map_err(failed)?;
    let plan = catalog
        .inject(&id, &params, &root, &target)
        .map_err(failed)?;
    let mut degraded = catalog.degraded.clone();
    let judge = Judge {
        home: &home,
        root: &plan.root,
        surface: "cli",
    };
    let ask = |request: &_| writes::ask(&home, &|| hook::start(&home), request);
    let applied = match dry_run {
        true => None,
        false => Some(
            plan.apply(force, |path, content| {
                judge.judge(path, content, ask, &mut degraded)
            })
            .map_err(failed)?,
        ),
    };
    if let Some(applied) = applied.as_ref().filter(|a| a.changed) {
        for lost in record(&home, &InjectionRecord::new(&plan, applied, "cli")) {
            if !degraded.contains(&lost) {
                degraded.push(lost);
            }
        }
    }
    let files = applied.as_ref().map_or(&plan.files, |a| &a.files);
    if json {
        let about = json!({
            "pattern_id": plan.pattern_id,
            "version": plan.version,
            "dry_run": dry_run,
            "applied": applied.is_some(),
            "files": files,
            "degraded": degraded,
        });
        return Ok(format!("{about}\n"));
    }
    let mut out = String::new();
    for file in files {
        let action = serde_json::to_value(file.action).unwrap_or_default();
        let _ = writeln!(out, "{} {}", action.as_str().unwrap_or_default(), file.path);
    }
    if !degraded.is_empty() {
        let _ = writeln!(out, "degraded: {}", degraded.join(", "));
    }
    if dry_run {
        out.push_str("nothing was written\n");
    }
    Ok(out
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect())
}
