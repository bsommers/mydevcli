//! `mcli lineage <file|commit>` (plan 13). Reads the local store; no daemon
//! needed. Text output is for this machine and shows paths; `--json` is the
//! export and holds none.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use mcli_agent::lineage::{self, Report, NOTE};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_lineage::Ref;

use crate::adapters::git;

fn failed(message: impl Into<String>) -> McliError {
    McliError::new(ErrorCode::Path, message)
}

/// One line of `git`'s output in `cwd`.
fn git_line(cwd: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

/// The git blob id of the file as it is now. No filter of the repository runs.
fn blob_of(file: &Path) -> Result<String, McliError> {
    let read = |e: std::io::Error| failed(format!("{}: {e}", file.display()));
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty());
    let name = file.file_name().ok_or_else(|| failed("not a file"))?;
    // git knows the repository's object format; without git, assume SHA-1.
    let hashed = git_line(
        dir.unwrap_or(Path::new(".")),
        &["hash-object", "--no-filters", "--", &name.to_string_lossy()],
    );
    match hashed {
        Some(id) => Ok(id),
        None => Ok(mcli_telemetry::blob_id(&std::fs::read(file).map_err(read)?)),
    }
}

/// The report and what was asked about.
fn answer(home: &McliHome, target: &str) -> Result<Report, McliError> {
    let file = PathBuf::from(target);
    if file.is_file() {
        let id = blob_of(&file)?;
        return match lineage::entity(home, &id)? {
            Some(iri) => lineage::query(home, &Ref::Entity(iri)),
            // Nothing was ever recorded on this machine.
            None => lineage::query(home, &Ref::Entities(Vec::new())),
        };
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let commit = format!("{target}^{{commit}}");
    let verify = ["rev-parse", "--verify", "--quiet", "--end-of-options"];
    if let Some(id) = git_line(&cwd, &[&verify[..], &[&commit]].concat()) {
        let report = lineage::query(home, &Ref::Commit(id.clone()))?;
        if report.graph.found {
            return Ok(report);
        }
        // A rebase makes new commit ids for the same content.
        let files = git::changed(&cwd, &id).map_err(|e| failed(e.0))?;
        let mut entities = Vec::new();
        for file in files.into_iter().flatten() {
            entities.extend(lineage::entity(home, &file.blob)?);
        }
        let by_content = lineage::query(home, &Ref::Entities(entities))?;
        return Ok(if by_content.graph.found {
            by_content
        } else {
            report
        });
    }
    // A file that is gone: the content last recorded at its path.
    let path = std::path::absolute(&file).map_err(|e| failed(e.to_string()))?;
    let report = lineage::query(home, &Ref::Path(path.to_string_lossy().into_owned()))?;
    if report.graph.found {
        return Ok(report);
    }
    Err(failed(format!(
        "{}: not a file, a commit or a recorded path",
        target.escape_debug()
    )))
}

fn text(target: &str, report: &Report) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| !c.is_control()).collect() };
    let mut out = String::new();
    if report.graph.found {
        let _ = writeln!(out, "lineage of {}", clean(target));
    } else {
        let _ = writeln!(
            out,
            "no lineage recorded for {}: unknown from here",
            clean(target)
        );
    }
    for node in &report.graph.nodes {
        let _ = write!(out, "\n{}", node.id);
        if let Some(outcome) = &node.outcome {
            let _ = write!(out, " ({outcome})");
        }
        if let Some(ended) = &node.ended_at {
            let _ = write!(out, " {ended}");
        }
        out.push('\n');
        for path in report.paths.get(&node.id).into_iter().flatten() {
            let _ = writeln!(out, "  path: {}", clean(path));
        }
        for edge in &node.edges {
            let _ = write!(out, "  {} {}", edge.relation.key(), edge.target);
            if let Some(plan) = &edge.plan {
                let _ = write!(out, " following {plan}");
            }
            out.push('\n');
        }
    }
    out.push('\n');
    for gap in &report.graph.gaps {
        let _ = writeln!(out, "gap: {gap}");
    }
    let _ = writeln!(out, "note: this {NOTE}");
    out
}

pub(crate) fn run(env: &dyn Env, target: &str, json: bool) -> Result<String, McliError> {
    let home = McliHome::resolve(env)?;
    let report = answer(&home, target)?;
    Ok(if json {
        format!("{}\n", report.export())
    } else {
        text(target, &report)
    })
}
