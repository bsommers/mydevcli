//! Use cases behind the lifecycle verbs (plan 24). Git and the agent are ports:
//! nothing here spawns a process or opens a socket.

use std::collections::BTreeSet;

use mcli_contracts::{
    Explanation, HookEvalResponse, Patch, StagedFile, Trigger, VerbAction, VerbOutcome, VerbResult,
    VERB_SCHEMA,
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

/// The worktree, where `remediate` writes.
pub trait Worktree {
    /// Applies `patch` to `path` if the file still holds what the patch was made
    /// from; with `write` unset, only says whether it would. The error is why not.
    fn patch(&self, path: &str, patch: &Patch, write: bool) -> Result<(), String>;
}

pub struct RemediateInput {
    pub dry_run: bool,
    /// What a failure to read the changes does.
    pub on_unread: FailAction,
}

pub struct Remediated {
    pub checked: Checked,
    /// The diffs a dry run would apply.
    pub diffs: Vec<String>,
}

/// A remediation that could not be made.
pub fn remediate_failed(why: String, dry_run: bool) -> Remediated {
    Remediated {
        checked: Checked {
            result: VerbResult {
                dry_run,
                error: Some(why),
                ..result("remediate", VerbOutcome::Error)
            },
            response: None,
        },
        diffs: Vec::new(),
    }
}

/// Applies the patches offered for what is staged, one file at a time: a verdict
/// carries at most one. The index is never touched, so the findings stand until
/// the patched files are staged.
pub fn remediate(
    vcs: &dyn Vcs,
    judge: &dyn Judge,
    worktree: &dyn Worktree,
    input: &RemediateInput,
) -> Remediated {
    let (changes, response) = match vcs.changes(&Scope::Staged) {
        Ok(changes) => (changes.clone(), judge.judge(Trigger::PreCommit, changes)),
        Err(VcsError::Scope(why)) => return remediate_failed(why, input.dry_run),
        Err(VcsError::Unread(why)) => (Changes::default(), unchecked(input.on_unread, &why)),
    };
    let paths: BTreeSet<&str> = response
        .findings
        .iter()
        .filter_map(|f| f.path.as_deref())
        .collect();
    let mut actions = Vec::new();
    let mut diffs = Vec::new();
    // Files whose blocking findings the patch covers, and those it does not.
    let (mut fixed, mut left) = (0, 0);
    for path in paths {
        let mut one = changes.clone();
        if !one.retain_under(&[path.to_string()]) {
            left += 1;
            continue;
        }
        let verdict = judge.judge(Trigger::PreCommit, one);
        let applied = verdict.patch.as_ref().map(|patch| {
            let done = worktree.patch(path, patch, !input.dry_run);
            let (action, detail) = match &done {
                Ok(()) if input.dry_run => ("would-patch", path.to_string()),
                Ok(()) => ("patched", path.to_string()),
                Err(why) => ("unpatched", format!("{path}: {why}")),
            };
            if done.is_ok() && input.dry_run {
                diffs.push(patch.unified_diff.clone());
            }
            actions.push(VerbAction {
                action: action.into(),
                detail,
            });
            done.is_ok()
        });
        if verdict.decision == Decision::Allow {
            continue;
        }
        // The patch does not say which findings it fixes, so only a file with
        // one rule's findings is known to be covered.
        let one_rule = verdict
            .findings
            .windows(2)
            .all(|w| w[0].rule_id == w[1].rule_id);
        if applied == Some(true) && verdict.decision == Decision::Patch && one_rule {
            fixed += 1;
        } else {
            left += 1;
        }
    }
    let covered = response.decision == Decision::Allow
        || (fixed > 0
            && left == 0
            && response.degraded.is_empty()
            && response.findings.iter().all(|f| f.path.is_some()));
    Remediated {
        checked: Checked {
            result: VerbResult {
                dry_run: input.dry_run,
                findings: response.findings.clone(),
                actions,
                degraded: response.degraded.clone(),
                ..result(
                    "remediate",
                    if covered {
                        VerbOutcome::Pass
                    } else {
                        VerbOutcome::Blocked
                    },
                )
            },
            response: Some(response),
        },
        diffs,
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

    /// Blocks each file it is shown; offers a patch for one shown alone.
    struct Patching {
        rules: &'static [&'static str],
    }

    impl Judge for Patching {
        fn judge(&self, _: Trigger, changes: Changes) -> HookEvalResponse {
            let mut response = unchecked(FailAction::Warn, "x");
            response.degraded.clear();
            response.decision = Decision::Patch;
            response.findings = changes
                .staged
                .iter()
                .flat_map(|f| {
                    self.rules.iter().map(|rule| mcli_contracts::Finding {
                        rule_id: (*rule).into(),
                        severity: mcli_contracts::Severity::High,
                        message: "m".into(),
                        path: Some(f.path.clone()),
                        line: None,
                        concepts: Vec::new(),
                    })
                })
                .collect();
            response.patch = (changes.staged.len() == 1).then(|| Patch {
                unified_diff: changes.staged[0].path.clone(),
                base_sha256: String::new(),
            });
            response
        }
    }

    /// Refuses `b`; records what it was told to write.
    #[derive(Default)]
    struct Tree(RefCell<Vec<(String, bool)>>);

    impl Worktree for Tree {
        fn patch(&self, path: &str, _: &Patch, write: bool) -> Result<(), String> {
            self.0.borrow_mut().push((path.into(), write));
            if path == "b" {
                Err("changed".into())
            } else {
                Ok(())
            }
        }
    }

    fn fix(
        files: Vec<&'static str>,
        rules: &'static [&'static str],
        dry_run: bool,
    ) -> (Remediated, Vec<(String, bool)>) {
        let tree = Tree::default();
        let input = RemediateInput {
            dry_run,
            on_unread: FailAction::Warn,
        };
        let done = remediate(&Repo(Ok(files)), &Patching { rules }, &tree, &input);
        (done, tree.0.into_inner())
    }

    #[test]
    fn every_file_gets_its_own_patch() {
        let (done, wrote) = fix(vec!["a", "c"], &["r"], false);
        assert_eq!(wrote, [("a".into(), true), ("c".into(), true)]);
        assert_eq!(done.checked.result.outcome, VerbOutcome::Pass);
        assert_eq!(done.checked.result.actions[1].action, "patched");
    }

    #[test]
    fn a_refused_patch_or_a_second_rule_stays_blocked() {
        let (done, _) = fix(vec!["a", "b"], &["r"], false);
        assert_eq!(done.checked.result.outcome, VerbOutcome::Blocked);
        assert_eq!(done.checked.result.actions[1].detail, "b: changed");
        let (done, _) = fix(vec!["a", "c"], &["r", "s"], false);
        assert_eq!(done.checked.result.outcome, VerbOutcome::Blocked);
    }

    #[test]
    fn a_dry_run_writes_nothing() {
        let (done, wrote) = fix(vec!["a", "c"], &["r"], true);
        assert!(wrote.iter().all(|(_, write)| !write), "{wrote:?}");
        assert_eq!(done.checked.result.actions[0].action, "would-patch");
        assert_eq!(done.diffs, ["a", "c"]);
        assert!(done.checked.result.dry_run);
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
