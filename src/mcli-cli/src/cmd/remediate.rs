//! `mcli remediate`: the worktree behind the port of `mcli_domain::verbs`, and
//! the rendering of what it did. No policy here.

use std::path::Path;

use mcli_contracts::{Patch, VerbOutcome};
use mcli_core::Env;
use mcli_domain::verbs::{self, RemediateInput, Remediated, Worktree};
use mcli_engine::patch;

use super::check::{place, Agent, Git, Place};
use crate::adapters::{self, clean, describe};
use crate::{exit, hook, Outcome};

struct Files<'a>(&'a Path);

impl Worktree for Files<'_> {
    fn patch(&self, path: &str, offered: &Patch, write: bool) -> Result<(), String> {
        if patch::target(offered) != Some(path) {
            return Err("the patch is for another file".into());
        }
        let done = match write {
            true => patch::apply(self.0, offered).map(drop),
            false => patch::check(self.0, offered),
        };
        done.map_err(|e| e.to_string())
    }
}

pub(super) fn run(env: &dyn Env, dry_run: bool, json: bool) -> Outcome {
    let done = match place(env) {
        Ok(Place { home, root, .. }) => {
            let input = RemediateInput {
                dry_run,
                on_unread: hook::action(&home, &root),
            };
            let agent = Agent {
                home: &home,
                root: &root,
                // A bypass only silences findings, which is nothing to fix.
                bypass: false,
                actor: adapters::actor(env),
            };
            verbs::remediate(&Git(&root), &agent, &Files(&root), &input)
        }
        Err(why) => verbs::remediate_failed(why, dry_run),
    };
    render(done, json)
}

fn render(done: Remediated, json: bool) -> Outcome {
    let Remediated { checked, diffs } = done;
    let result = checked.result;
    let code = match result.outcome {
        VerbOutcome::Pass => exit::OK,
        VerbOutcome::Blocked | VerbOutcome::Error => exit::FAILED,
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if json {
        // Strings, numbers and booleans only: serialising cannot fail.
        stdout = serde_json::to_string(&result).unwrap_or_default();
        stdout.push('\n');
    } else if let Some(why) = &result.error {
        stderr = format!("error: {why}\n");
    } else {
        if let Some(mut response) = checked.response {
            // What happened to each patch is said below.
            response.patch = None;
            stdout = describe(&response, None);
        }
        for action in &result.actions {
            let what = action.action.replace('-', " ");
            stdout.push_str(&format!("{what}: {}\n", clean(&action.detail)));
        }
        for line in diffs.iter().flat_map(|d| d.lines()) {
            stdout.push_str(&clean(line));
            stdout.push('\n');
        }
        if result.actions.is_empty() {
            stdout.push_str("nothing to patch\n");
        } else if result.actions.iter().any(|a| a.action == "patched") {
            stdout.push_str("review the changes, `git add` them, then `mcli check`\n");
        }
        stdout.push_str(match result.outcome {
            VerbOutcome::Pass => "remediate: done\n",
            _ => "remediate: blocked\n",
        });
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
