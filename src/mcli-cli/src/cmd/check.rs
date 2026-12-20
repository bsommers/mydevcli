//! `mcli check`: git and the agent behind the ports of `mcli_domain::verbs`,
//! and the rendering of what it decides. No policy here.

use std::path::{Component, Path, PathBuf};

use mcli_contracts::{Actor, HookEvalResponse, Trigger, VerbAction, VerbOutcome};
use mcli_core::{Env, McliHome};
use mcli_domain::verbs::{self, Changes, CheckInput, Checked, Judge, Scope, Vcs, VcsError};

use crate::adapters::{self, describe, git, AdapterError};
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

pub(super) struct Git<'a>(pub(super) &'a Path);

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
            Scope::Outgoing(to) => git::outgoing(self.0, &to.remote, &to.branch).map_err(unread),
        }
    }
}

pub(super) struct Agent<'a> {
    pub(super) home: &'a McliHome,
    pub(super) root: &'a Path,
    pub(super) bypass: bool,
    /// Who is asking: a person, or the assistant running this.
    pub(super) actor: Actor,
}

impl Judge for Agent<'_> {
    fn judge(&self, trigger: Trigger, changes: Changes) -> HookEvalResponse {
        let action = hook::action(self.home, self.root);
        hook::check(
            self.home,
            self.actor.clone(),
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
pub(super) fn under_root(root: &Path, cwd: &Path, paths: &[String]) -> Result<Vec<String>, String> {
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
    render("check", checked, note.as_deref(), strict, json)
}

/// Where a verb that works on a repository runs.
pub(super) struct Place {
    pub(super) home: McliHome,
    pub(super) cwd: PathBuf,
    pub(super) root: PathBuf,
}

pub(super) fn place(env: &dyn Env) -> Result<Place, String> {
    let home = McliHome::resolve(env).map_err(|e| e.to_string())?;
    let cwd = std::env::current_dir().map_err(|e| format!("cannot tell where this runs: {e}"))?;
    if !git::in_worktree(&cwd) {
        return Err("not inside a git worktree".into());
    }
    let root = hook::worktree(&cwd);
    Ok(Place { home, cwd, root })
}

/// The result, and how to apply its patch.
fn evaluate(
    env: &dyn Env,
    paths: &[String],
    scope: Scope,
    strict: bool,
) -> (Checked, Option<String>) {
    let failed = |why: String| (verbs::check_failed(why), None);
    let Place { home, cwd, root } = match place(env) {
        Ok(place) => place,
        Err(why) => return failed(why),
    };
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
        actor: adapters::actor(env),
    };
    let mut checked = verbs::check(&Git(&root), &agent, &input);
    let note = offer_patch(env, &home, &root, &mut checked);
    (checked, note)
}

/// Saves the patch a verdict offers and records that in the result.
pub(super) fn offer_patch(
    env: &dyn Env,
    home: &McliHome,
    root: &Path,
    checked: &mut Checked,
) -> Option<String> {
    let note = checked
        .response
        .as_ref()
        .and_then(|r| hook::keep_patch(env, home, &root.to_string_lossy(), r));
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
    note
}

/// How `keep_patch` introduces the command that applies what it saved.
const APPLY: &str = "to apply it: ";

pub(super) fn render(
    verb: &str,
    checked: Checked,
    note: Option<&str>,
    strict: bool,
    json: bool,
) -> Outcome {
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
        let verdict = match result.outcome {
            VerbOutcome::Pass => "pass",
            _ => "blocked",
        };
        stdout.push_str(&format!("{verb}: {verdict}\n"));
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
