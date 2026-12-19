//! `mcli commit` and `mcli push`: git's writes behind the port of
//! `mcli_domain::verbs`, and the rendering of what happened. No policy here.

use std::io::IsTerminal;
use std::path::Path;

use mcli_contracts::VerbOutcome;
use mcli_core::Env;
use mcli_domain::verbs::{
    self, Changes, Checked, CommitInput, Message, PushInput, Scope, Target, Vcs, VcsError,
    VcsWrite, LISTED_COMMITS,
};

use super::check::{offer_patch, place, Agent, Git, Place};
use crate::adapters::{self, clean, describe, git, AdapterError};
use crate::{exit, hook, Outcome};

struct Repo<'a> {
    root: &'a Path,
    /// A message file is named from here.
    cwd: &'a Path,
}

impl Vcs for Repo<'_> {
    fn changes(&self, scope: &Scope) -> Result<Changes, VcsError> {
        Git(self.root).changes(scope)
    }
}

impl VcsWrite for Repo<'_> {
    fn merging(&self) -> bool {
        git::merging(self.root)
    }

    fn commit(&self, message: &Message) -> Result<(), String> {
        // One argument each, so no message is ever read as an option.
        let arg = match message {
            Message::Text(text) => Some(format!("--message={text}")),
            Message::File(path) => Some(format!("--file={path}")),
            Message::Editor => None,
        };
        git::commit(self.cwd, arg.as_deref()).map_err(|AdapterError(why)| why)
    }

    fn target(&self, remote: Option<&str>, branch: Option<&str>) -> Result<Target, String> {
        git::target(self.root, remote, branch)
            .map(|(remote, branch)| Target { remote, branch })
            .map_err(|AdapterError(why)| why)
    }

    fn outgoing(&self, to: &Target) -> Result<Vec<String>, String> {
        // One more than is listed, to say that there are more.
        git::outgoing_commits(self.root, &to.remote, &to.branch, LISTED_COMMITS + 1)
            .map_err(|AdapterError(why)| why)
    }

    fn push(&self, to: &Target) -> Result<(), String> {
        git::push(self.root, &to.remote, &to.branch).map_err(|AdapterError(why)| why)
    }
}

pub(super) fn commit(
    env: &dyn Env,
    message: Option<String>,
    file: Option<String>,
    dry_run: bool,
    json: bool,
) -> Outcome {
    let message = match (message, file) {
        (Some(text), _) => Message::Text(text),
        (None, Some(path)) => Message::File(path),
        (None, None) => Message::Editor,
    };
    // An editor needs a terminal, and would write into the JSON.
    if message == Message::Editor && !dry_run && (json || !std::io::stdin().is_terminal()) {
        let why = "error: give the message with -m or -F: there is no editor to ask with\n";
        return Outcome::failure(exit::USAGE, why.into());
    }
    let run = |repo: &Repo, agent: &Agent, on_unread| {
        let input = CommitInput {
            message,
            dry_run,
            on_unread,
        };
        verbs::commit(repo, agent, &input)
    };
    change(env, "commit", dry_run, json, run)
}

pub(super) fn push(
    env: &dyn Env,
    remote: Option<String>,
    branch: Option<String>,
    dry_run: bool,
    json: bool,
) -> Outcome {
    let run = |repo: &Repo, agent: &Agent, on_unread| {
        let input = PushInput {
            remote,
            branch,
            dry_run,
            on_unread,
        };
        verbs::push(repo, agent, &input)
    };
    change(env, "push", dry_run, json, run)
}

fn change(
    env: &dyn Env,
    verb: &str,
    dry_run: bool,
    json: bool,
    run: impl FnOnce(&Repo, &Agent, mcli_domain::fallback::FailAction) -> Checked,
) -> Outcome {
    let (mut checked, note) = match place(env) {
        Ok(Place { home, cwd, root }) => {
            let agent = Agent {
                home: &home,
                root: &root,
                bypass: env.var(hook::BYPASS).is_some_and(|why| !why.is_empty()),
                actor: adapters::actor(env),
            };
            let repo = Repo {
                root: &root,
                cwd: &cwd,
            };
            let mut checked = run(&repo, &agent, hook::action(&home, &root));
            let note = offer_patch(env, &home, &root, &mut checked);
            (checked, note)
        }
        Err(why) => (verbs::change_failed(verb, why, dry_run), None),
    };
    let result = &mut checked.result;
    let code = match result.outcome {
        VerbOutcome::Pass => exit::OK,
        VerbOutcome::Blocked | VerbOutcome::Error => exit::FAILED,
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if json {
        // Strings, numbers and booleans only: serialising cannot fail.
        stdout = serde_json::to_string(result).unwrap_or_default();
        stdout.push('\n');
    } else {
        if let Some(response) = &checked.response {
            stdout = describe(response, note.as_deref());
        }
        for action in &result.actions {
            // `describe` has said what became of the patch.
            if !action.action.starts_with("patch-") {
                let what = action.action.replace('-', " ");
                stdout.push_str(&format!("{what}: {}\n", clean(&action.detail)));
            }
        }
        if let Some(why) = &result.error {
            stderr = format!("error: {why}\n");
        } else {
            stdout.push_str(match result.outcome {
                VerbOutcome::Pass => "done\n",
                _ => "blocked\n",
            });
        }
    }
    Outcome {
        code,
        stdout,
        stderr,
    }
}
