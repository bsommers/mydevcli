//! `mcli test`: the worktree and its runners behind the port of
//! `mcli_domain::verbs`, and the rendering. No policy here: the table of
//! runners is the domain's, and nothing in the repository adds a row.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use mcli_contracts::VerbOutcome;
use mcli_core::Env;
use mcli_domain::verbs::{self, Project, Runner, TestInput};

use super::check::{place, Place};
use crate::adapters::clean;
use crate::{exit, Outcome};

/// `package.json` is read to this size, and no more.
const MAX_MANIFEST: u64 = 1 << 20;

struct Tree<'a>(&'a Path);

impl Project for Tree<'_> {
    fn has(&self, name: &str) -> bool {
        // A link could name a file outside the worktree: only a regular file counts.
        std::fs::symlink_metadata(self.0.join(name)).is_ok_and(|m| m.file_type().is_file())
    }

    fn npm_test(&self) -> bool {
        let path = self.0.join("package.json");
        if !self.has("package.json") {
            return false;
        }
        let mut bytes = Vec::new();
        let read = std::fs::File::open(path)
            .and_then(|f| f.take(MAX_MANIFEST + 1).read_to_end(&mut bytes));
        if read.is_err() || bytes.len() as u64 > MAX_MANIFEST {
            return false;
        }
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|v| v["scripts"]["test"].as_str().map(|s| !s.trim().is_empty()))
            .unwrap_or(false)
    }

    fn run(&self, runner: &Runner) -> Result<Option<i32>, String> {
        // Said first, so a person sees what is about to run their repository's code.
        eprintln!("+ {}", clean(&runner.line()));
        // Its output goes to stderr, so `--json` leaves standard output alone.
        let status = Command::new(runner.program)
            .args(&runner.args)
            .current_dir(self.0)
            .stdin(Stdio::null())
            .stdout(std::io::stderr())
            .status()
            .map_err(|e| e.to_string())?;
        Ok(status.code())
    }
}

pub(super) fn run(env: &dyn Env, extra: Vec<String>, dry_run: bool, json: bool) -> Outcome {
    let done = match place(env) {
        Ok(Place { root, .. }) => verbs::test(&Tree(&root), &TestInput { extra, dry_run }),
        Err(why) => verbs::test_failed(why, dry_run),
    };
    let result = done.result;
    let code = match result.outcome {
        VerbOutcome::Pass => exit::OK,
        VerbOutcome::Blocked | VerbOutcome::Error => exit::FAILED,
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if json {
        stdout = serde_json::to_string(&result).unwrap_or_default();
        stdout.push('\n');
    } else if let Some(why) = &result.error {
        stderr = format!("error: {}\n", clean(why));
    } else {
        for action in &result.actions {
            let what = action.action.replace('-', " ");
            stdout.push_str(&format!("{what}: {}\n", clean(&action.detail)));
        }
        stdout.push_str(match result.outcome {
            VerbOutcome::Pass if result.dry_run => "test: nothing run\n",
            VerbOutcome::Pass => "test: passed\n",
            _ => "test: failed\n",
        });
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
