//! `mcli ontology` (plan 26): export, compare and view. Which source, format
//! and viewer are used comes from `<mcli home>/ontology.json`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::Subcommand;
use mcli_contracts::base_iri;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_ontology::{
    diff, exporter, open, record_seen, visible, Config, Diff, Loaded, OntologySource,
    RegistrySource, BUILTIN,
};
use serde_json::{json, Value};

use crate::Outcome;

const DEFAULT_FORMAT: &str = "stack-1.0.0";

#[derive(Subcommand)]
pub enum Action {
    /// Write an ontology in a viewer's format
    Export {
        /// stack-1.0.0 (default), scene-1.0.0 or graph-1.0.0
        #[arg(long)]
        format: Option<String>,
        /// A configured source; default: the active one
        #[arg(long)]
        source: Option<String>,
        /// Include the two upper tiers (for ontologists)
        #[arg(long)]
        all_tiers: bool,
        /// Write here instead of standard output
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// What changed between two sources
    Diff {
        old: String,
        new: String,
        /// Include the two upper tiers (for ontologists)
        #[arg(long)]
        all_tiers: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Export, then run the configured viewer
    View {
        /// A configured source; default: the active one
        #[arg(long)]
        source: Option<String>,
        /// Include the two upper tiers (for ontologists)
        #[arg(long)]
        all_tiers: bool,
        /// Where to write the export; default: in the mcli home
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

/// A source that was read, and what to say about it.
struct Source {
    loaded: Loaded,
    about: Value,
}

fn load(env: &dyn Env, name: Option<&str>) -> Result<Source, McliError> {
    let base = base_iri(env)?;
    // Naming the built-in source needs no configuration, not even a good one.
    let (name, loaded, previous) = if name == Some(BUILTIN) {
        (BUILTIN.into(), RegistrySource::builtin(&base).load()?, None)
    } else {
        let home = McliHome::resolve(env)?;
        let config = Config::load(&home)?;
        let name = name.unwrap_or(&config.active).to_owned();
        if name == BUILTIN {
            (name, RegistrySource::builtin(&base).load()?, None)
        } else {
            let source = config.source(&name)?;
            let loaded = open(&source.format, &source.path, &base)?.load()?;
            let previous = record_seen(&home, &name, &loaded)?;
            (name, loaded, previous)
        }
    };
    let mut about = json!({"name": name, "version": loaded.version, "sha256": loaded.sha256});
    if let Some(previous) = previous {
        about["previous_sha256"] = previous.into();
    }
    Ok(Source { loaded, about })
}

struct Export {
    bytes: Vec<u8>,
    about: Value,
    hidden: usize,
}

fn render(source: Source, format: &str, all_tiers: bool) -> Result<Export, McliError> {
    let exporter = exporter(format)?;
    let (graph, hidden) = if all_tiers {
        (source.loaded.graph, 0)
    } else {
        visible(&source.loaded.graph)
    };
    Ok(Export {
        bytes: exporter.export(&graph)?,
        about: json!({
            "source": source.about,
            "format": format,
            "concepts": graph.concepts.len(),
            "relations": graph.relations.len(),
            "hidden_concepts": hidden,
        }),
        hidden,
    })
}

/// Never silent about what was left out or what changed since the last read.
fn notes(export: &Export) -> String {
    let mut notes = String::new();
    if export.hidden > 0 {
        notes.push_str(&format!(
            "note: {} upper-tier concepts not exported (--all-tiers)\n",
            export.hidden
        ));
    }
    let source = &export.about["source"];
    if source.get("previous_sha256").is_some() {
        notes.push_str(&format!(
            "note: source {} has changed since it was last read\n",
            source["name"].as_str().unwrap_or_default()
        ));
    }
    notes
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), McliError> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| McliError::new(ErrorCode::Io, format!("{}: {e}", path.display())))
}

fn summary(export: &Export, file: &Path) -> String {
    let a = &export.about;
    let s = &a["source"];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    format!(
        "wrote {}\n{} concepts, {} relations ({}) from {} {} {}\n",
        file.display(),
        a["concepts"],
        a["relations"],
        text(&a["format"]),
        text(&s["name"]),
        text(&s["version"]),
        text(&s["sha256"]),
    )
}

fn export(
    env: &dyn Env,
    format: Option<&str>,
    source: Option<&str>,
    all_tiers: bool,
    out: Option<&Path>,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let format = format.unwrap_or(DEFAULT_FORMAT);
    let export = render(load(env, source)?, format, all_tiers)?;
    let mut about = export.about.clone();
    let stdout = match out {
        Some(path) => {
            save(path, &export.bytes)?;
            about["file"] = path.to_string_lossy().into();
            if as_json {
                format!("{about}\n")
            } else {
                summary(&export, path)
            }
        }
        None if as_json => {
            about["document"] = serde_json::from_slice(&export.bytes)
                .map_err(|e| McliError::new(ErrorCode::Io, e.to_string()))?;
            format!("{about}\n")
        }
        None => String::from_utf8_lossy(&export.bytes).into_owned(),
    };
    Ok(Outcome {
        stderr: notes(&export),
        ..Outcome::success(stdout)
    })
}

/// One line for each change.
fn lines(diff: &Diff) -> String {
    let mut out = String::new();
    for (verb, list) in [("added", &diff.added), ("removed", &diff.removed)] {
        for e in list {
            out.push_str(&format!(
                "{verb} {} (tier {}) {:?}\n",
                e.id, e.tier, e.label
            ));
        }
    }
    for c in &diff.renamed {
        out.push_str(&format!("renamed {} -> {}\n", c.id, c.to));
    }
    for c in &diff.retiered {
        out.push_str(&format!("re-tiered {} {} -> {}\n", c.id, c.from, c.to));
    }
    for c in &diff.reparented {
        out.push_str(&format!(
            "re-parented {} [{}] -> [{}]\n",
            c.id,
            c.from.join(", "),
            c.to.join(", ")
        ));
    }
    for c in &diff.relabelled {
        out.push_str(&format!("relabelled {} {:?} -> {:?}\n", c.id, c.from, c.to));
    }
    for (verb, list) in [
        ("relation added", &diff.relations_added),
        ("relation removed", &diff.relations_removed),
    ] {
        for r in list {
            out.push_str(&format!("{verb} {r}\n"));
        }
    }
    if diff.upper_tier_changes > 0 {
        out.push_str(&format!(
            "{} upper-tier changes not listed (--all-tiers)\n",
            diff.upper_tier_changes
        ));
    }
    if out.is_empty() {
        out.push_str("no differences\n");
    }
    out
}

/// Text from a source must not drive the terminal.
fn printable(text: String) -> String {
    text.chars()
        .map(|c| if c.is_control() && c != '\n' { '?' } else { c })
        .collect()
}

fn compare(
    env: &dyn Env,
    old: &str,
    new: &str,
    all_tiers: bool,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let old = load(env, Some(old))?;
    let new = load(env, Some(new))?;
    let diff = diff(&old.loaded.graph, &new.loaded.graph, all_tiers);
    Ok(Outcome::success(if as_json {
        format!(
            "{}\n",
            json!({"old": old.about, "new": new.about, "diff": diff})
        )
    } else {
        printable(lines(&diff))
    }))
}

fn view(
    env: &dyn Env,
    source: Option<&str>,
    all_tiers: bool,
    out: Option<PathBuf>,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let home = McliHome::resolve(env)?;
    let Some(viewer) = Config::load(&home)?.viewer else {
        return Err(
            McliError::new(ErrorCode::Environment, "no viewer is configured").hint(format!(
                "set \"viewer\" in {}",
                home.root().join(mcli_ontology::CONFIG_FILE).display()
            )),
        );
    };
    let export = render(load(env, source)?, &viewer.format, all_tiers)?;
    home.ensure()?;
    let file = match out {
        // The viewer runs in the mcli home, so it needs the whole path.
        Some(path) => std::path::absolute(&path)
            .map_err(|e| McliError::new(ErrorCode::Path, format!("{}: {e}", path.display())))?,
        None => home.root().join("ontology-view.json"),
    };
    save(&file, &export.bytes)?;

    let url = viewer.url.unwrap_or_default();
    if let Some((program, args)) = viewer.command.split_first() {
        let path = file.to_string_lossy();
        let mut args: Vec<String> = args
            .iter()
            .map(|a| a.replace("{url}", &url).replace("{file}", &path))
            .collect();
        if !viewer
            .command
            .iter()
            .any(|a| a.contains("{file}") || a.contains("{url}"))
        {
            args.push(path.into_owned());
        }
        // No shell, and never the current directory, which may be a repository.
        // The viewer's output goes to stderr so that ours stays parseable.
        let status = Command::new(program)
            .args(args)
            .current_dir(home.root())
            .stdin(Stdio::null())
            .stdout(std::io::stderr())
            .status()
            .map_err(|e| McliError::new(ErrorCode::Io, format!("viewer {program:?}: {e}")))?;
        if !status.success() {
            return Err(McliError::new(
                ErrorCode::Io,
                format!("viewer {program:?} failed: {status}"),
            ));
        }
    }

    let stdout = if as_json {
        let mut about = export.about.clone();
        about["file"] = file.to_string_lossy().into();
        if !url.is_empty() {
            about["url"] = url.into();
        }
        format!("{about}\n")
    } else if url.is_empty() {
        summary(&export, &file)
    } else {
        format!("{}open {url}\n", summary(&export, &file))
    };
    Ok(Outcome {
        stderr: notes(&export),
        ..Outcome::success(stdout)
    })
}

pub fn run(env: &dyn Env, action: Action) -> Result<Outcome, McliError> {
    match action {
        Action::Export {
            format,
            source,
            all_tiers,
            out,
            json,
        } => export(
            env,
            format.as_deref(),
            source.as_deref(),
            all_tiers,
            out.as_deref(),
            json,
        ),
        Action::Diff {
            old,
            new,
            all_tiers,
            json,
        } => compare(env, &old, &new, all_tiers, json),
        Action::View {
            source,
            all_tiers,
            out,
            json,
        } => view(env, source.as_deref(), all_tiers, out, json),
    }
}
