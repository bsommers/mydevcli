//! Use cases behind the lifecycle verbs (plan 24). Git and the agent are ports:
//! nothing here spawns a process or opens a socket.

use std::collections::BTreeSet;

use mcli_contracts::{
    Explanation, HookEvalResponse, StagedFile, Trigger, VerbOutcome, VerbResult, VERB_SCHEMA,
};
use mcli_core::Decision;

use crate::fallback::{unchecked, FailAction};

/// The files about to be committed or published.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Changes {
    pub staged: Vec<StagedFile>,
    /// Those of `staged` that are symlinks.
    pub symlinks: BTreeSet<String>,
    /// Paths the contract cannot carry.
    pub unsendable: Vec<String>,
}

impl Changes {
    /// Keeps what is at or below any of `paths`, which are relative to the
    /// worktree root; an empty one is the root itself. Says whether anything is left.
    fn retain_under(&mut self, paths: &[String]) -> bool {
        let under = |file: &str| {
            paths.iter().any(|p| {
                p.is_empty()
                    || file
                        .strip_prefix(p.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        self.staged.retain(|f| under(&f.path));
        self.symlinks.retain(|f| under(f));
        self.unsendable.retain(|f| under(f));
        !(self.staged.is_empty() && self.unsendable.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// The index, as `pre-commit` sees it.
    Staged,
    /// Every blob that `from..to` would publish, as `pre-push` sees it.
    Range { from: String, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsError {
    /// The scope names nothing: the request is wrong, so nothing is judged.
    Scope(String),
    /// The changes exist but could not be read: the fail policy decides.
    Unread(String),
}

pub trait Vcs {
    fn changes(&self, scope: &Scope) -> Result<Changes, VcsError>;
}

/// The verdict a hook would get, including what stands in when no rule ran.
pub trait Judge {
    fn judge(&self, trigger: Trigger, changes: Changes) -> HookEvalResponse;
}

pub struct CheckInput {
    pub scope: Scope,
    /// Relative to the worktree root; empty means everything.
    pub paths: Vec<String>,
    /// Anything left unchecked blocks.
    pub strict: bool,
    /// What a failure to read the changes does.
    pub on_unread: FailAction,
}

pub struct Checked {
    pub result: VerbResult,
    /// The verdict behind the result; `None` if there is none to show.
    pub response: Option<HookEvalResponse>,
}

fn result(verb: &str, outcome: VerbOutcome) -> VerbResult {
    VerbResult {
        schema: VERB_SCHEMA.into(),
        verb: verb.into(),
        outcome,
        dry_run: false,
        findings: Vec::new(),
        actions: Vec::new(),
        degraded: Vec::new(),
        error: None,
        explanation: None,
    }
}

/// A check that could not be made.
pub fn check_failed(why: String) -> Checked {
    Checked {
        result: VerbResult {
            error: Some(why),
            ..result("check", VerbOutcome::Error)
        },
        response: None,
    }
}

pub fn check(vcs: &dyn Vcs, judge: &dyn Judge, input: &CheckInput) -> Checked {
    let trigger = match input.scope {
        Scope::Staged => Trigger::PreCommit,
        Scope::Range { .. } => Trigger::PrePush,
    };
    let response = match vcs.changes(&input.scope) {
        Ok(mut changes) => {
            if !input.paths.is_empty() && !changes.retain_under(&input.paths) {
                return check_failed("no change to check under the given paths".into());
            }
            judge.judge(trigger, changes)
        }
        Err(VcsError::Scope(why)) => return check_failed(why),
        // As in the hook.
        Err(VcsError::Unread(why)) => unchecked(input.on_unread, &why),
    };
    let blocked =
        response.decision != Decision::Allow || (input.strict && !response.degraded.is_empty());
    Checked {
        result: VerbResult {
            findings: response.findings.clone(),
            degraded: response.degraded.clone(),
            ..result(
                "check",
                if blocked {
                    VerbOutcome::Blocked
                } else {
                    VerbOutcome::Pass
                },
            )
        },
        response: Some(response),
    }
}

/// The result of `explain`: a rule found, or why there is none to show.
pub fn explained(found: Result<Explanation, String>, degraded: Vec<String>) -> VerbResult {
    let done = |outcome| VerbResult {
        degraded,
        ..result("explain", outcome)
    };
    match found {
        Ok(explanation) => VerbResult {
            explanation: Some(explanation),
            ..done(VerbOutcome::Pass)
        },
        Err(why) => VerbResult {
            error: Some(why),
            ..done(VerbOutcome::Error)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcli_contracts::FileStatus;
    use std::cell::RefCell;

    struct Repo(Result<Vec<&'static str>, VcsError>);

    impl Vcs for Repo {
        fn changes(&self, _: &Scope) -> Result<Changes, VcsError> {
            let files = self.0.clone()?;
            Ok(Changes {
                staged: files
                    .into_iter()
                    .map(|path| StagedFile {
                        path: path.into(),
                        status: FileStatus::Added,
                        blob_sha: "0".repeat(40),
                    })
                    .collect(),
                ..Changes::default()
            })
        }
    }

    #[derive(Default)]
    struct Fixed {
        degraded: bool,
        asked: RefCell<Vec<(Trigger, Vec<String>)>>,
    }

    impl Judge for Fixed {
        fn judge(&self, trigger: Trigger, changes: Changes) -> HookEvalResponse {
            let paths = changes.staged.into_iter().map(|f| f.path).collect();
            self.asked.borrow_mut().push((trigger, paths));
            let mut response = unchecked(FailAction::Warn, "x");
            response.findings.clear();
            if !self.degraded {
                response.degraded.clear();
            }
            response
        }
    }

    fn input(paths: &[&str], strict: bool) -> CheckInput {
        CheckInput {
            scope: Scope::Staged,
            paths: paths.iter().map(|p| p.to_string()).collect(),
            strict,
            on_unread: FailAction::Warn,
        }
    }

    #[test]
    fn paths_keep_whole_components_only() {
        let judge = Fixed::default();
        let repo = Repo(Ok(vec!["src/a.rs", "srcx/b.rs", "c.rs"]));
        check(&repo, &judge, &input(&["src", "c.rs"], false));
        check(&repo, &judge, &input(&[""], false));
        let asked = judge.asked.borrow();
        assert_eq!(asked[0].1, ["src/a.rs", "c.rs"]);
        assert_eq!(asked[1].1.len(), 3);
        assert_eq!(asked[0].0, Trigger::PreCommit);
    }

    #[test]
    fn a_path_with_nothing_to_check_is_an_error_not_a_pass() {
        let judge = Fixed::default();
        let checked = check(&Repo(Ok(vec!["a"])), &judge, &input(&["b"], false));
        assert_eq!(checked.result.outcome, VerbOutcome::Error);
        assert!(judge.asked.borrow().is_empty());
    }

    #[test]
    fn strict_blocks_on_a_gap() {
        let judge = Fixed {
            degraded: true,
            ..Fixed::default()
        };
        let repo = Repo(Ok(vec![]));
        let lax = check(&repo, &judge, &input(&[], false));
        let strict = check(&repo, &judge, &input(&[], true));
        assert_eq!(lax.result.outcome, VerbOutcome::Pass);
        assert_eq!(strict.result.outcome, VerbOutcome::Blocked);
    }

    #[test]
    fn a_scope_that_names_nothing_is_never_judged() {
        let repo = Repo(Err(VcsError::Scope("no such commit".into())));
        let judge = Fixed::default();
        let checked = check(&repo, &judge, &input(&[], false));
        assert_eq!(checked.result.outcome, VerbOutcome::Error);
        assert!(judge.asked.borrow().is_empty());
    }

    #[test]
    fn unreadable_changes_follow_the_fail_policy() {
        let repo = Repo(Err(VcsError::Unread("git diff failed".into())));
        for (action, outcome) in [
            (FailAction::Warn, VerbOutcome::Pass),
            (FailAction::FailClosed, VerbOutcome::Blocked),
        ] {
            let mut input = input(&[], false);
            input.on_unread = action;
            let checked = check(&repo, &Fixed::default(), &input);
            assert_eq!(checked.result.outcome, outcome);
            assert_eq!(checked.result.degraded, ["agent"]);
        }
    }
}
