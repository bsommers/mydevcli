//! `mcli sync`, `lock` and `init` (plan 07). Pack sources and trust come from
//! the mcli home, never from the repository.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mcli_agent::rules::SOURCES_FILE;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_packs::{
    detect_workspace, init_stack, ConflictKind, SourcesConfig, Store, SyncError, SyncOptions,
    SyncReport, Update,
};
use serde_json::json;

use crate::{exit, hook, Outcome};

pub(crate) fn sources(home: &McliHome) -> Result<SourcesConfig, McliError> {
    let path = home.root().join(SOURCES_FILE);
    let hint = format!(
        "list `packs` and `trust` in {}, writable only by you",
        path.display()
    );
    SourcesConfig::load(&path)
        .map_err(|e| McliError::new(ErrorCode::Environment, e.to_string()).hint(hint))
}

fn repository() -> Result<PathBuf, McliError> {
    let cwd = std::env::current_dir()
        .map_err(|e| McliError::new(ErrorCode::Path, format!("current directory: {e}")))?;
    Ok(hook::project_root(&cwd))
}

fn failed(e: SyncError) -> McliError {
    let code = match e {
        SyncError::Config(_) => ErrorCode::Environment,
        _ => ErrorCode::Io,
    };
    McliError::new(code, e.to_string())
}

/// Text from a pack or source must not drive the terminal.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn lines(report: &SyncReport) -> String {
    let mut out = String::new();
    for p in &report.locked {
        out.push_str(&format!(
            "{}@{} {} signed by {}\n",
            clean(&p.name),
            clean(&p.version),
            clean(&p.digest),
            clean(&p.signer),
        ));
    }
    for c in &report.changed {
        out.push_str(&format!(
            "changed {} {} -> {}\n",
            clean(&c.name),
            clean(c.from.as_deref().unwrap_or("none")),
            clean(&c.to),
        ));
    }
    for c in &report.conflicts {
        out.push_str(&format!(
            "conflict {}: {} used, {} {}\n",
            clean(&c.rule_id),
            clean(&c.winner),
            clean(&c.loser),
            match c.kind {
                ConflictKind::Overridden => "overridden",
                ConflictKind::WeakeningIgnored => "tried to weaken it; ignored",
            },
        ));
    }
    for f in &report.failures {
        out.push_str(&format!(
            "failed {}: {}\n",
            clean(&f.name),
            clean(&f.message)
        ));
    }
    if !report.degraded.is_empty() {
        out.push_str(&format!(
            "degraded: {}\n",
            clean(&report.degraded.join(", "))
        ));
    }
    out
}

/// Exit 1 when any pack failed, after reporting every pack.
fn outcome(report: &SyncReport, lock: &Path, last: &str, as_json: bool) -> Outcome {
    let stdout = if as_json {
        let failures: Vec<_> = report
            .failures
            .iter()
            .map(|f| {
                json!({
                    "name": f.name,
                    "kind": format!("{:?}", f.kind).to_lowercase(),
                    "message": f.message,
                })
            })
            .collect();
        let changed: Vec<_> = report
            .changed
            .iter()
            .map(|c| json!({"name": c.name, "from": c.from, "to": c.to}))
            .collect();
        let conflicts: Vec<_> = report
            .conflicts
            .iter()
            .map(|c| {
                json!({
                    "rule_id": c.rule_id,
                    "winner": c.winner,
                    "loser": c.loser,
                    "weakening_ignored": c.kind == ConflictKind::WeakeningIgnored,
                })
            })
            .collect();
        let about = json!({
            "lock": lock.to_string_lossy(),
            "packs": report.locked,
            "failures": failures,
            "changed": changed,
            "conflicts": conflicts,
            "degraded": report.degraded,
            "revision": report.revision,
            "activated": report.activated,
        });
        format!("{about}\n")
    } else {
        format!("{}{last}\n", lines(report))
    };
    Outcome {
        code: if report.failures.is_empty() {
            exit::OK
        } else {
            exit::FAILED
        },
        ..Outcome::success(stdout)
    }
}

pub fn sync(env: &dyn Env, allow_downgrade: bool, as_json: bool) -> Result<Outcome, McliError> {
    let home = McliHome::resolve(env)?;
    home.ensure()?;
    let config = sources(&home)?;
    let store = Store::new(home.root());
    let mut options = SyncOptions::new(store.home_lock(), SystemTime::now());
    options.allow_downgrade = allow_downgrade;
    let report = store.sync(&config, &options).map_err(failed)?;
    let last = if report.activated {
        "activated; a running agent picks it up within seconds"
    } else {
        "nothing activated"
    };
    Ok(outcome(&report, &options.lock_path, last, as_json))
}

pub fn lock(env: &dyn Env, update: Option<String>, as_json: bool) -> Result<Outcome, McliError> {
    let home = McliHome::resolve(env)?;
    home.ensure()?;
    let config = sources(&home)?;
    let root = repository()?;
    let mut options = SyncOptions::new(root.join("mcli.lock"), SystemTime::now());
    options.activate = false;
    options.workspace = Some(detect_workspace(&root));
    if let Some(pack) = update {
        if !config.packs.iter().any(|p| p.name == pack) {
            return Err(McliError::new(
                ErrorCode::Environment,
                format!("pack {pack} is not configured"),
            )
            .hint(format!("see `packs` in {SOURCES_FILE} in the mcli home")));
        }
        options.update = Update::Pack(pack);
    }
    let report = Store::new(home.root())
        .sync(&config, &options)
        .map_err(failed)?;
    let last = format!("lock: {}", options.lock_path.display());
    Ok(outcome(&report, &options.lock_path, &last, as_json))
}

pub fn init(stack: &str, as_json: bool) -> Result<Outcome, McliError> {
    let root = repository()?;
    let had_lock = root.join("mcli.lock").symlink_metadata().is_ok();
    let workspace = init_stack(&root, stack).map_err(|e| {
        McliError::new(ErrorCode::Path, e.to_string()).hint("nothing existing is overwritten")
    })?;
    let lock = if had_lock { "kept" } else { "created" };
    Ok(Outcome::success(if as_json {
        let about = json!({
            "root": root.to_string_lossy(),
            "stack": stack,
            "lock": lock,
            "languages": workspace.languages,
            "tags": workspace.tags,
        });
        format!("{about}\n")
    } else {
        format!(
            "{}: stack {stack}, mcli.lock {lock}\nfill the lock with `mcli lock`\n",
            root.display()
        )
    }))
}
