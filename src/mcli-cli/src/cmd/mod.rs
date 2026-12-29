//! The command tree. Each plan adds its commands here.

pub(crate) mod agent;
mod change;
mod check;
mod config;
mod doctor;
mod explain;
mod lineage;
mod mcp;
mod ontology;
mod org;
mod pack;
mod patch;
mod paths;
mod pattern;
mod probe;
mod remediate;
mod report;
mod scan;
mod stats;
mod sync;
mod telemetry;
mod testrun;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use mcli_core::{Env, McliError};

use crate::install::{self, Account};
use crate::{exit, hook, Outcome};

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
    /// Answer one git or assistant hook (run by the hooks `bootstrap` installs)
    Hook {
        /// git:pre-commit, git:pre-push, ai:<harness>:pre or ai:<harness>:post
        event: String,
        /// What git passes to the hook
        args: Vec<String>,
        /// The mcli home the hook was installed for
        #[arg(long)]
        home: Option<PathBuf>,
    },
    /// Wire git and AI assistants to the agent
    Bootstrap {
        /// Show what would change
        #[arg(long)]
        dry_run: bool,
        /// git, claude-code; default: git and each assistant present
        #[arg(long, value_delimiter = ',')]
        surface: Vec<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Totals from the local event store
    Stats {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Undo `bootstrap`
    Uninstall {
        /// Show what would change
        #[arg(long)]
        dry_run: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check the daemon and each surface
    Doctor {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// See and control what is recorded and sent
    Telemetry {
        #[command(subcommand)]
        action: telemetry::Action,
    },
    /// Export, compare and view ontologies
    Ontology {
        #[command(subcommand)]
        action: ontology::Action,
    },
    /// Fetch, verify and activate the configured packs
    Sync {
        /// Accept a version lower than one already seen
        #[arg(long)]
        allow_downgrade: bool,
        /// Move a pack's pin to the newest release its constraint allows
        /// (every pack when no name is given)
        #[arg(long, num_args = 0..=1)]
        update: Option<Option<String>>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Write this repository's mcli.lock without activating anything
    Lock {
        /// Move this pack to the newest release its constraint allows
        #[arg(long)]
        update: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Build, sign and verify rule packs
    Pack {
        #[command(subcommand)]
        action: pack::Action,
    },
    /// Publish, install and inspect the organisation configuration
    Org {
        #[command(subcommand)]
        action: org::Action,
    },
    /// See and tighten the rules in force
    Config {
        #[command(subcommand)]
        action: config::Action,
    },
    /// Explain how a file or commit came to be, from what mcli observed
    Lineage {
        /// A file, or a commit
        target: String,
        /// Print the shareable JSON: no paths
        #[arg(long)]
        json: bool,
    },
    /// Start a repository's mcli.lock and stack tag
    Init {
        #[arg(long)]
        stack: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Scaffold files from the patterns of installed packs
    Pattern {
        #[command(subcommand)]
        action: pattern::Action,
    },
    /// Offer patterns and approved tools to AI assistants over MCP
    Mcp {
        #[command(subcommand)]
        action: mcp::Action,
    },
    /// Apply a patch a hook offered
    Patch {
        #[command(subcommand)]
        action: patch::Action,
    },
    /// Judge the change about to land, as the git hooks would
    Check {
        /// Only these files and directories
        paths: Vec<String>,
        /// What `a..b` would push, instead of what is staged
        #[arg(long, value_name = "A..B", value_parser = check::range)]
        range: Option<(String, String)>,
        /// Fail when anything could not be checked
        #[arg(long)]
        strict: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Judge every tracked file, as `check` judges a change
    Scan {
        /// Only these files and directories
        paths: Vec<String>,
        /// Fail when anything could not be checked
        #[arg(long)]
        strict: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Apply the patches offered for what is staged to the worktree
    Remediate {
        /// Show the patches without applying them
        #[arg(long)]
        dry_run: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Account for what mcli observed here: local only, and not proof of compliance
    Report {
        /// What to report
        #[arg(long, value_enum, default_value = "summary")]
        kind: report::Kind,
        /// Only records from the last 30m, 24h or 7d
        #[arg(long, value_name = "AGE", value_parser = report::age)]
        since: Option<u64>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Run the repository's tests, as the toolchain it uses would
    Test {
        /// Show the command without running it
        #[arg(long)]
        dry_run: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Passed to the one runner, after `--`
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Check what is staged, then `git commit` it
    Commit {
        /// The commit message
        #[arg(short, long, allow_hyphen_values = true, conflicts_with = "file")]
        message: Option<String>,
        /// Read the commit message from a file; `-` is standard input
        #[arg(short = 'F', long, allow_hyphen_values = true)]
        file: Option<String>,
        /// Show what would be committed
        #[arg(long)]
        dry_run: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check the commits a remote lacks, then `git push` the branch
    Push {
        /// A configured remote; default: where git would push the branch
        remote: Option<String>,
        /// A local branch; default: the current one
        branch: Option<String>,
        /// Show what would be pushed
        #[arg(long)]
        dry_run: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Say what a rule does, why it is in force and where it comes from
    Explain {
        /// The id a finding shows
        rule_id: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Show where mcli keeps its state
    Paths {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

impl Command {
    pub fn run(self, env: &dyn Env) -> Result<Outcome, McliError> {
        let done = |stdout| Ok(Outcome::success(stdout));
        // Bootstrap and uninstall report lines; `--json` wraps them (G12).
        let report = |json: bool, dry_run: bool, text: String| {
            done(if json {
                let lines: Vec<&str> = text.lines().collect();
                format!(
                    "{}\n",
                    serde_json::json!({"dry_run": dry_run, "lines": lines})
                )
            } else {
                text
            })
        };
        match self {
            Command::Agent { action } => done(agent::run(env, action)?),
            Command::Paths { json } => done(paths::run(env, json)?),
            Command::Check {
                paths,
                range,
                strict,
                json,
            } => Ok(check::run(env, &paths, range, strict, json)),
            Command::Scan {
                paths,
                strict,
                json,
            } => Ok(scan::run(env, &paths, strict, json)),
            Command::Commit {
                message,
                file,
                dry_run,
                json,
            } => Ok(change::commit(env, message, file, dry_run, json)),
            Command::Push {
                remote,
                branch,
                dry_run,
                json,
            } => Ok(change::push(env, remote, branch, dry_run, json)),
            Command::Report { kind, since, json } => Ok(report::run(env, kind, since, json)),
            Command::Test {
                dry_run,
                json,
                args,
            } => Ok(testrun::run(env, args, dry_run, json)),
            Command::Remediate { dry_run, json } => Ok(remediate::run(env, dry_run, json)),
            Command::Explain { rule_id, json } => Ok(explain::run(env, &rule_id, json)),
            Command::Hook { event, args, home } => {
                Ok(hook::run(env, home.as_deref(), &event, &args))
            }
            Command::Bootstrap {
                dry_run,
                surface,
                json,
            } => {
                let text = install::bootstrap(&Account::resolve(env)?, &surface, dry_run)?;
                report(json, dry_run, text)
            }
            Command::Uninstall { dry_run, json } => {
                let text = install::uninstall(&Account::resolve(env)?, dry_run)?;
                report(json, dry_run, text)
            }
            Command::Doctor { json } => {
                let (stdout, passed) = doctor::run(env, json)?;
                let code = if passed { exit::OK } else { exit::FAILED };
                Ok(Outcome {
                    code,
                    ..Outcome::success(stdout)
                })
            }
            Command::Stats { json } => done(stats::run(env, json)?),
            Command::Ontology { action } => ontology::run(env, action),
            Command::Telemetry { action } => done(telemetry::run(env, action)?),
            Command::Sync {
                allow_downgrade,
                update,
                json,
            } => sync::sync(env, allow_downgrade, update, json),
            Command::Lock { update, json } => sync::lock(env, update, json),
            Command::Pack { action } => pack::run(env, action),
            Command::Org { action } => org::run(env, action),
            Command::Init { stack, json } => sync::init(&stack, json),
            Command::Patch { action } => patch::run(env, action),
            Command::Mcp { action } => done(mcp::run(env, action)?),
            Command::Pattern { action } => done(pattern::run(env, action)?),
            Command::Config { action } => done(config::run(env, action)?),
            Command::Lineage { target, json } => done(lineage::run(env, &target, json)?),
        }
    }
}
