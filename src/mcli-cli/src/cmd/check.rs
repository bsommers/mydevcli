//! `mcli check`: git and the agent behind the ports of `mcli_domain::verbs`,
//! and the rendering of what it decides. No policy here.

use std::path::{Component, Path, PathBuf};

use mcli_contracts::{HookEvalResponse, Trigger, VerbAction, VerbOutcome};
use mcli_core::{Env, McliHome};
use mcli_domain::verbs::{self, Changes, CheckInput, Checked, Judge, Scope, Vcs, VcsError};

use crate::adapters::{describe, git, AdapterError};
use crate::{exit, hook, Outcome};

/// `a..b`, both ends named.
pub(super) fn range(value: &str) -> Result<(String, String), String> {
    match value.split_once("..") {
        Some((from, to)) if !from.is_empty() && !to.is_empty() && !to.starts_with('.') => {
            Ok((from.into(), to.into()))
        }
        _ => Err("expected <a>..<b>".into()),
    }
}

struct Git<'a>(&'a Path);

impl Vcs for Git<'_> {
    fn changes(&self, scope: &Scope) -> Result<Changes, VcsError> {
        let unread = |AdapterError(why)| VcsError::Unread(why);
        match scope {
            Scope::Staged => git::staged(self.0).map_err(unread),
            Scope::Range { from, to } => {
                let resolve = |rev| {
                    git::resolve(self.0, rev).map_err(|AdapterError(why)| VcsError::Scope(why))
                };
                git::range(self.0, &resolve(from)?, &resolve(to)?).map_err(unread)
            }
        }
    }
}

struct Agent<'a> {
    home: &'a McliHome,
    root: &'a Path,
    bypass: bool,
}

impl Judge for Agent<'_> {
    fn judge(&self, trigger: Trigger, changes: Changes) -> HookEvalResponse {
        let action = hook::action(self.home, self.root);
        hook::check(
            self.home,
            "cli",
            trigger,
            self.root,
            action,
            changes,
            self.bypass,
        )
    }
}

/// `paths` as given in `cwd`, made relative to `root`. Lexical: a deleted file
/// still has a name.
fn under_root(root: &Path, cwd: &Path, paths: &[String]) -> Result<Vec<String>, String> {
    paths
        .iter()
        .map(|given| {
            let mut full = PathBuf::new();
            for part in cwd.join(given).components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        full.pop();
                    }
                    other => full.push(other),
                }
            }
            full.strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("{given:?} is outside the worktree"))
        })
        .collect()
}

pub(super) fn run(
    env: &dyn Env,
    paths: &[String],
    range: Option<(String, String)>,
    strict: bool,
    json: bool,
) -> Outcome {
    let scope = match range {
        Some((from, to)) => Scope::Range { from, to },
        None => Scope::Staged,
    };
    let (checked, note) = evaluate(env, paths, scope, strict);
    render(checked, note.as_deref(), strict, json)
}

/// The result, and how to apply its patch.
fn evaluate(
    env: &dyn Env,
    paths: &[String],
    scope: Scope,
    strict: bool,
) -> (Checked, Option<String>) {
    let failed = |why: String| (verbs::check_failed(why), None);
    let home = match McliHome::resolve(env) {
        Ok(home) => home,
        Err(e) => return failed(e.to_string()),
    };
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => return failed(format!("cannot tell where this runs: {e}")),
    };
    if !git::in_worktree(&cwd) {
        return failed("not inside a git worktree".into());
    }
    let root = hook::worktree(&cwd);
    let paths = match under_root(&root, &cwd, paths) {
        Ok(paths) => paths,
        Err(why) => return failed(why),
    };
    let input = CheckInput {
        scope,
        paths,
        strict,
        on_unread: hook::action(&home, &root),
    };
    let agent = Agent {
        home: &home,
        root: &root,
        bypass: env.var(hook::BYPASS).is_some_and(|why| !why.is_empty()),
    };
    let mut checked = verbs::check(&Git(&root), &agent, &input);
    let note = checked
        .response
        .as_ref()
        .and_then(|r| hook::keep_patch(env, &home, &root.to_string_lossy(), r));
    if let Some(note) = &note {
        checked.result.actions.push(match note.strip_prefix(APPLY) {
            Some(command) => VerbAction {
                action: "patch-offered".into(),
                detail: command.into(),
            },
            None => VerbAction {
                action: "patch-not-saved".into(),
                detail: note.clone(),
            },
        });
    }
    (checked, note)
}

/// How `keep_patch` introduces the command that applies what it saved.
const APPLY: &str = "to apply it: ";

fn render(checked: Checked, note: Option<&str>, strict: bool, json: bool) -> Outcome {
    let Checked { result, response } = checked;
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
        if let Some(response) = &response {
            stdout = describe(response, note);
        }
        if strict && !result.degraded.is_empty() {
            stdout.push_str("--strict: not everything was checked\n");
        }
        stdout.push_str(match result.outcome {
            VerbOutcome::Pass => "check: pass\n",
            _ => "check: blocked\n",
        });
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
