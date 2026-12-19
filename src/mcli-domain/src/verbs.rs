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
    /// Every blob that pushing to `target` would publish.
    Outgoing(Target),
}

/// Where a push goes: a configured remote, and a local branch that keeps its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub remote: String,
    pub branch: String,
}

/// Where the commit message comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Text(String),
    /// A path, or `-` for standard input.
    File(String),
    /// Git asks for it.
    Editor,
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

/// What `commit` and `push` need of git on top of reading. Only `commit` and
/// `push` write; neither can add to the index, amend or force.
pub trait VcsWrite: Vcs {
    /// A merge is in progress, so a commit with nothing staged still records it.
    fn merging(&self) -> bool;
    /// Commits the index as it is, running every git hook.
    fn commit(&self, message: &Message) -> Result<(), String>;
    /// The configured remote and local branch meant; the error says why there is none.
    fn target(&self, remote: Option<&str>, branch: Option<&str>) -> Result<Target, String>;
    /// The commits the push would publish, one line each.
    fn outgoing(&self, target: &Target) -> Result<Vec<String>, String>;
    /// Sends the branch under its own name, running every git hook.
    fn push(&self, target: &Target) -> Result<(), String>;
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
        Scope::Range { .. } | Scope::Outgoing(_) => Trigger::PrePush,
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

/// The largest file `scan` will ask about: the engine's own limit, over which it
/// refuses the whole request. Keep the two equal.
pub const SCAN_MAX_FILE: u64 = 2 * 1024 * 1024;
/// What one request to the agent carries, so memory stays bounded however large the tree.
const SCAN_BATCH_FILES: usize = 200;
const SCAN_BATCH_BYTES: u64 = 16 * 1024 * 1024;
/// Skips named one by one; the rest are counted.
const SCAN_LISTED_SKIPS: usize = 50;

/// One tracked file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedFile {
    pub path: String,
    pub blob_sha: String,
    pub size: u64,
}

/// Every file git tracks, as the index holds it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tracked {
    pub files: Vec<TrackedFile>,
    pub symlinks: BTreeSet<String>,
    /// Submodules: another repository's content.
    pub submodules: BTreeSet<String>,
    /// Paths the contract cannot carry.
    pub unsendable: Vec<String>,
}

pub trait Listing {
    fn tracked(&self) -> Result<Tracked, VcsError>;
}

pub struct ScanInput {
    pub paths: Vec<String>,
    pub strict: bool,
    pub on_unread: FailAction,
}

pub fn scan_failed(why: String) -> Checked {
    Checked {
        result: VerbResult {
            error: Some(why),
            ..result("scan", VerbOutcome::Error)
        },
        response: None,
    }
}

/// Judges every tracked file under `paths`, a bounded batch at a time. What is
/// not judged is named in `degraded`: a clean scan is not a claim of security.
pub fn scan(list: &dyn Listing, judge: &dyn Judge, input: &ScanInput) -> Checked {
    let tracked = match list.tracked() {
        Ok(tracked) => tracked,
        Err(VcsError::Scope(why)) => return scan_failed(why),
        Err(VcsError::Unread(why)) => {
            return finish(unchecked(input.on_unread, &why), Vec::new(), input.strict)
        }
    };
    let under = |file: &str| {
        input.paths.is_empty()
            || input.paths.iter().any(|p| {
                p.is_empty()
                    || file
                        .strip_prefix(p.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
    };
    let mut skipped: Vec<String> = Vec::new();
    let mut wanted = Vec::new();
    let mut seen = 0usize;
    for file in tracked.files {
        if !under(&file.path) {
            continue;
        }
        seen += 1;
        if tracked.symlinks.contains(&file.path) {
            skipped.push(format!("skipped {}: symbolic link", file.path));
        } else if tracked.submodules.contains(&file.path) {
            skipped.push(format!("skipped {}: submodule", file.path));
        } else if file.size > SCAN_MAX_FILE {
            skipped.push(format!(
                "skipped {}: {} bytes, over the {SCAN_MAX_FILE} byte limit",
                file.path, file.size
            ));
        } else {
            wanted.push(file);
        }
    }
    for path in tracked.unsendable.iter().filter(|p| under(p)) {
        seen += 1;
        skipped.push(format!("skipped {path:?}: path cannot be sent"));
    }
    if seen == 0 {
        return scan_failed("no tracked file under the given paths".into());
    }

    let mut merged: Option<HookEvalResponse> = None;
    let mut judged = 0usize;
    let mut batch = Changes::default();
    let mut bytes = 0u64;
    let flush = |batch: &mut Changes, merged: &mut Option<HookEvalResponse>| {
        if batch.staged.is_empty() {
            return;
        }
        let response = judge.judge(Trigger::PreCommit, std::mem::take(batch));
        match merged {
            None => *merged = Some(response),
            Some(into) => {
                into.decision = into.decision.max(response.decision);
                into.findings.extend(response.findings);
                for note in response.degraded {
                    if !into.degraded.contains(&note) {
                        into.degraded.push(note);
                    }
                }
                // One patch fits one file; a scan over many offers none.
                into.patch = None;
                into.escalation = into.escalation.take().or(response.escalation);
            }
        }
    };
    for file in wanted {
        if batch.staged.len() >= SCAN_BATCH_FILES || bytes + file.size > SCAN_BATCH_BYTES {
            flush(&mut batch, &mut merged);
            bytes = 0;
        }
        bytes += file.size;
        judged += 1;
        batch.staged.push(StagedFile {
            path: file.path,
            status: mcli_contracts::FileStatus::Added,
            blob_sha: file.blob_sha,
        });
    }
    flush(&mut batch, &mut merged);

    let mut response = merged.unwrap_or_else(|| {
        // Everything was skipped: no rule ran.
        let mut none = unchecked(FailAction::Warn, "every file was skipped");
        none.findings.clear();
        none.degraded.clear();
        none
    });
    if skipped.len() > SCAN_LISTED_SKIPS {
        let more = skipped.len() - SCAN_LISTED_SKIPS;
        skipped.truncate(SCAN_LISTED_SKIPS);
        skipped.push(format!("and {more} more skipped"));
    }
    let mut degraded = response.degraded.clone();
    degraded.extend(skipped);
    response.degraded = degraded;
    let mut done = finish(response, Vec::new(), input.strict);
    done.result
        .actions
        .push(action("scanned", format!("{judged} of {seen} files")));
    done
}

fn finish(response: HookEvalResponse, actions: Vec<VerbAction>, strict: bool) -> Checked {
    let blocked = response.decision != Decision::Allow || (strict && !response.degraded.is_empty());
    Checked {
        result: VerbResult {
            findings: response.findings.clone(),
            degraded: response.degraded.clone(),
            actions,
            ..result(
                "scan",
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

pub struct CommitInput {
    pub message: Message,
    pub dry_run: bool,
    /// What a failure to read the changes does.
    pub on_unread: FailAction,
}

pub struct PushInput {
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub dry_run: bool,
    /// What a failure to read the changes does.
    pub on_unread: FailAction,
}

/// A `commit` or `push` that could not be made.
pub fn change_failed(verb: &str, why: String, dry_run: bool) -> Checked {
    Checked {
        result: VerbResult {
            dry_run,
            error: Some(why),
            ..result(verb, VerbOutcome::Error)
        },
        response: None,
    }
}

fn action(action: &str, detail: String) -> VerbAction {
    VerbAction {
        action: action.into(),
        detail,
    }
}

/// How many commits `push` lists.
pub const LISTED_COMMITS: usize = 100;

/// `check` of what is staged, then the commit. Anything but allow stops before
/// git writes; the hooks git runs judge again.
pub fn commit(vcs: &dyn VcsWrite, judge: &dyn Judge, input: &CommitInput) -> Checked {
    let failed = |why| change_failed("commit", why, input.dry_run);
    let mut files = Vec::new();
    let response = match vcs.changes(&Scope::Staged) {
        Ok(changes) => {
            if changes.staged.is_empty() && changes.unsendable.is_empty() && !vcs.merging() {
                return failed("nothing is staged to commit".into());
            }
            files = changes
                .staged
                .iter()
                .map(|f| (f.status, f.path.clone()))
                .chain(
                    changes
                        .unsendable
                        .iter()
                        .map(|p| (mcli_contracts::FileStatus::Modified, p.clone())),
                )
                .collect();
            judge.judge(Trigger::PreCommit, changes)
        }
        Err(VcsError::Scope(why)) => return failed(why),
        Err(VcsError::Unread(why)) => unchecked(input.on_unread, &why),
    };
    let mut error = None;
    let (state, outcome) = if response.decision != Decision::Allow {
        ("not-committed", VerbOutcome::Blocked)
    } else if input.dry_run {
        ("would-commit", VerbOutcome::Pass)
    } else {
        match vcs.commit(&input.message) {
            Ok(()) => ("committed", VerbOutcome::Pass),
            Err(why) => {
                error = Some(why);
                ("not-committed", VerbOutcome::Error)
            }
        }
    };
    let mut actions = vec![action(state, format!("{} file(s)", files.len()))];
    actions.extend(files.into_iter().map(|(status, path)| {
        let status = serde_name(status);
        action("file", format!("{status} {path}"))
    }));
    changed("commit", outcome, input.dry_run, actions, error, response)
}

fn serde_name(status: mcli_contracts::FileStatus) -> &'static str {
    use mcli_contracts::FileStatus::*;
    match status {
        Added => "added",
        Modified => "modified",
        Deleted => "deleted",
        Renamed => "renamed",
    }
}

/// `check` of every blob the push would publish, then the push.
pub fn push(vcs: &dyn VcsWrite, judge: &dyn Judge, input: &PushInput) -> Checked {
    let failed = |why| change_failed("push", why, input.dry_run);
    let target = match vcs.target(input.remote.as_deref(), input.branch.as_deref()) {
        Ok(target) => target,
        Err(why) => return failed(why),
    };
    // What cannot be listed cannot be shown, so it is not sent.
    let commits = match vcs.outgoing(&target) {
        Ok(commits) => commits,
        Err(why) => return failed(why),
    };
    let response = match vcs.changes(&Scope::Outgoing(target.clone())) {
        Ok(changes) => judge.judge(Trigger::PrePush, changes),
        Err(VcsError::Scope(why)) => return failed(why),
        Err(VcsError::Unread(why)) => unchecked(input.on_unread, &why),
    };
    let mut error = None;
    let (state, outcome) = if response.decision != Decision::Allow {
        ("not-pushed", VerbOutcome::Blocked)
    } else if input.dry_run {
        ("would-push", VerbOutcome::Pass)
    } else {
        match vcs.push(&target) {
            Ok(()) => ("pushed", VerbOutcome::Pass),
            Err(why) => {
                error = Some(why);
                ("not-pushed", VerbOutcome::Error)
            }
        }
    };
    let mut actions = vec![action(
        state,
        format!("{} to {}", target.branch, target.remote),
    )];
    let more = commits.len() > LISTED_COMMITS;
    actions.extend(
        commits
            .into_iter()
            .take(LISTED_COMMITS)
            .map(|line| action("commit", line)),
    );
    if more {
        actions.push(action("commit", "and more".into()));
    }
    changed("push", outcome, input.dry_run, actions, error, response)
}

fn changed(
    verb: &str,
    outcome: VerbOutcome,
    dry_run: bool,
    actions: Vec<VerbAction>,
    error: Option<String>,
    response: HookEvalResponse,
) -> Checked {
    Checked {
        result: VerbResult {
            dry_run,
            findings: response.findings.clone(),
            actions,
            degraded: response.degraded.clone(),
            error,
            ..result(verb, outcome)
        },
        response: Some(response),
    }
}

/// A test runner: a program and its arguments, never a shell line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    pub program: &'static str,
    pub args: Vec<String>,
}

impl Runner {
    /// As typed, for the person to read.
    pub fn line(&self) -> String {
        std::iter::once(self.program)
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The repository's files, and where tests run.
pub trait Project {
    /// Whether a file of this name is in the top directory of the worktree.
    fn has(&self, name: &str) -> bool;
    /// Whether `package.json` names a test script.
    fn npm_test(&self) -> bool;
    /// Runs `runner` in the worktree and says its exit code (`None`: no code, as
    /// when a signal ended it). The error is why it could not start.
    fn run(&self, runner: &Runner) -> Result<Option<i32>, String>;
}

pub struct TestInput {
    /// Appended to the one runner; refused when several are found.
    pub extra: Vec<String>,
    pub dry_run: bool,
}

/// The fixed table of toolchains: what a repository's files detect. No file
/// and no pack adds a row (24-TC-09).
pub fn detect(project: &dyn Project) -> Vec<Runner> {
    let row = |program, args: &[&str]| Runner {
        program,
        args: args.iter().map(|a| (*a).to_string()).collect(),
    };
    let mut found = Vec::new();
    if project.has("Cargo.toml") {
        found.push(row("cargo", &["test"]));
    }
    if project.has("go.mod") {
        found.push(row("go", &["test", "./..."]));
    }
    if ["pytest.ini", "conftest.py", "pyproject.toml"]
        .iter()
        .any(|f| project.has(f))
    {
        found.push(row("pytest", &[]));
    }
    if project.npm_test() {
        found.push(row("npm", &["test"]));
    }
    found
}

/// A `test` that could not be made.
pub fn test_failed(why: String, dry_run: bool) -> Checked {
    Checked {
        result: VerbResult {
            dry_run,
            error: Some(why),
            ..result("test", VerbOutcome::Error)
        },
        response: None,
    }
}

/// Runs the tests the table detects, each as typing it would. A failed run is
/// `blocked`; the runner's own exit code is in the action, not passed through.
pub fn test(project: &dyn Project, input: &TestInput) -> Checked {
    let failed = |why: String| test_failed(why, input.dry_run);
    let mut runners = detect(project);
    if runners.is_empty() {
        return failed(
            "no test runner detected (Cargo.toml, go.mod, pytest.ini, conftest.py, \
             pyproject.toml, or a package.json test script)"
                .into(),
        );
    }
    if !input.extra.is_empty() {
        if runners.len() > 1 {
            let names: Vec<_> = runners.iter().map(Runner::line).collect();
            return failed(format!(
                "arguments for the runner are ambiguous: found {}",
                names.join(" and ")
            ));
        }
        runners[0].args.extend(input.extra.iter().cloned());
    }
    let mut actions = Vec::new();
    let mut outcome = VerbOutcome::Pass;
    for runner in &runners {
        let line = runner.line();
        if input.dry_run {
            actions.push(action("would-run", line));
            continue;
        }
        match project.run(runner) {
            Ok(Some(0)) => actions.push(action("passed", line)),
            Ok(code) => {
                outcome = VerbOutcome::Blocked;
                let how = code.map_or("no exit code".to_string(), |c| format!("exit {c}"));
                actions.push(action("failed", format!("{line}: {how}")));
            }
            Err(why) => {
                outcome = VerbOutcome::Blocked;
                actions.push(action("failed", format!("{line}: cannot run: {why}")));
            }
        }
    }
    Checked {
        result: VerbResult {
            dry_run: input.dry_run,
            actions,
            ..result("test", outcome)
        },
        response: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Summary,
    Findings,
    Provenance,
    Architecture,
}

pub struct ReportInput {
    pub kind: ReportKind,
    /// Only what was recorded in the last this many seconds.
    pub since_secs: Option<u64>,
}

/// What the event store has counted since it began; it keeps no times.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Totals {
    pub events: u64,
    pub hooks: u64,
    pub dropped: u64,
    pub rejected: u64,
    pub decisions: Vec<(String, u64)>,
    pub modes: Vec<(String, u64)>,
}

/// What the lineage store holds, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lineage {
    pub activities: u64,
    pub outcomes: Vec<(String, u64)>,
    pub rules: Vec<(String, u64)>,
    /// Records that never reached the store.
    pub lost: u64,
    /// Records last seen longer ago than this many seconds may have been pruned.
    pub pruned_before_secs: Option<u64>,
}

/// The local sources a report reads. An `Ok(None)` is a source that holds
/// nothing yet; an error is one that could not be read.
pub trait Evidence {
    /// A keyed hash of the workspace root, if there is a worktree and a key.
    fn repo_id(&self) -> Result<Option<String>, String>;
    fn totals(&self) -> Result<Option<Totals>, String>;
    fn lineage(&self, since_secs: Option<u64>) -> Result<Option<Lineage>, String>;
}

/// What a report says about itself.
pub const REPORT_NOTE: &str = "this records observed actions on this machine; \
     it is not proof of compliance";

/// Providers of architecture and technology evidence (plans 10 to 12).
const PROVIDERS: [&str; 3] = [
    "capability catalog (plan 10)",
    "technology choices (plan 11)",
    "architecture drift (plan 12)",
];

/// An account of what was observed here. It succeeds with every source
/// absent, and names each one that is missing, stale or unreadable (G6).
/// Paths and identities are never in it (G5).
pub fn report(evidence: &dyn Evidence, input: &ReportInput) -> Checked {
    let mut actions = Vec::new();
    let mut degraded = Vec::new();
    let pairs = |list: &[(String, u64)]| {
        list.iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let want = |kinds: &[ReportKind]| kinds.contains(&input.kind);
    let (summary, findings, provenance, architecture) = (
        ReportKind::Summary,
        ReportKind::Findings,
        ReportKind::Provenance,
        ReportKind::Architecture,
    );

    match evidence.repo_id() {
        Ok(Some(id)) => actions.push(action("repo", id)),
        Ok(None) => degraded.push("repo id: no worktree, or nothing recorded here yet".into()),
        Err(why) => degraded.push(format!("repo id: {why}")),
    }
    if want(&[summary, findings]) {
        match evidence.totals() {
            Ok(Some(t)) => {
                if input.since_secs.is_some() {
                    degraded.push(
                        "telemetry: totals are kept since the store began, not by time".into(),
                    );
                }
                if want(&[summary]) {
                    actions.push(action(
                        "telemetry",
                        format!(
                            "{} events, {} hook evaluations, {} dropped, {} rejected",
                            t.events, t.hooks, t.dropped, t.rejected
                        ),
                    ));
                }
                actions.push(action("decisions", pairs(&t.decisions)));
                if want(&[findings]) {
                    actions.push(action("modes", pairs(&t.modes)));
                }
                if t.dropped > 0 {
                    degraded.push(format!("telemetry: {} events were dropped", t.dropped));
                }
            }
            Ok(None) => degraded.push("telemetry: nothing recorded yet".into()),
            Err(why) => degraded.push(format!("telemetry: {why}")),
        }
    }
    if want(&[summary, findings, provenance]) {
        match evidence.lineage(input.since_secs) {
            Ok(Some(l)) => {
                if want(&[summary, provenance]) {
                    actions.push(action("activities", l.activities.to_string()));
                    actions.push(action("outcomes", pairs(&l.outcomes)));
                }
                if want(&[summary, findings]) {
                    let shown = if want(&[summary]) { 5 } else { l.rules.len() };
                    for (rule, n) in l.rules.iter().take(shown) {
                        actions.push(action("rule", format!("{rule}: {n} activities")));
                    }
                }
                if l.lost > 0 {
                    degraded.push(format!(
                        "lineage: {} records never reached the store",
                        l.lost
                    ));
                }
                if let Some(secs) = l.pruned_before_secs {
                    let since_ok = input.since_secs.is_some_and(|s| s < secs);
                    if !since_ok {
                        degraded.push(format!(
                            "lineage: records older than {} days may have been pruned",
                            secs / 86_400
                        ));
                    }
                }
            }
            Ok(None) => degraded.push("lineage: nothing recorded yet".into()),
            Err(why) => degraded.push(format!("lineage: {why}")),
        }
    }
    if want(&[summary, architecture]) {
        for provider in PROVIDERS {
            degraded.push(format!("{provider}: not installed"));
        }
    }
    actions.push(action("note", REPORT_NOTE.into()));
    Checked {
        result: VerbResult {
            actions,
            degraded,
            ..result("report", VerbOutcome::Pass)
        },
        response: None,
    }
}

/// A `report` that could not be made.
pub fn report_failed(why: String) -> Checked {
    Checked {
        result: VerbResult {
            error: Some(why),
            ..result("report", VerbOutcome::Error)
        },
        response: None,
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

    /// Records what it was told to write.
    #[derive(Default)]
    struct Writing {
        files: Vec<&'static str>,
        merging: bool,
        fails: bool,
        wrote: RefCell<Vec<&'static str>>,
    }

    impl Vcs for Writing {
        fn changes(&self, scope: &Scope) -> Result<Changes, VcsError> {
            Repo(Ok(self.files.clone())).changes(scope)
        }
    }

    impl VcsWrite for Writing {
        fn merging(&self) -> bool {
            self.merging
        }
        fn commit(&self, _: &Message) -> Result<(), String> {
            self.wrote.borrow_mut().push("commit");
            match self.fails {
                true => Err("git commit exited 1".into()),
                false => Ok(()),
            }
        }
        fn target(&self, _: Option<&str>, _: Option<&str>) -> Result<Target, String> {
            Ok(Target {
                remote: "origin".into(),
                branch: "main".into(),
            })
        }
        fn outgoing(&self, _: &Target) -> Result<Vec<String>, String> {
            Ok(vec!["c".into(); LISTED_COMMITS + 1])
        }
        fn push(&self, _: &Target) -> Result<(), String> {
            self.wrote.borrow_mut().push("push");
            Ok(())
        }
    }

    fn both(vcs: &Writing, judge: &dyn Judge, dry_run: bool) -> [VerbResult; 2] {
        let on_unread = FailAction::Warn;
        let message = Message::Editor;
        let commit_input = CommitInput {
            message,
            dry_run,
            on_unread,
        };
        let push_input = PushInput {
            remote: None,
            branch: None,
            dry_run,
            on_unread,
        };
        [
            commit(vcs, judge, &commit_input).result,
            push(vcs, judge, &push_input).result,
        ]
    }

    #[test]
    fn git_writes_only_after_allow_and_never_in_a_dry_run() {
        let vcs = Writing {
            files: vec!["a"],
            ..Writing::default()
        };
        for result in both(&vcs, &Patching { rules: &["r"] }, false) {
            assert_eq!(result.outcome, VerbOutcome::Blocked);
        }
        for result in both(&vcs, &Fixed::default(), true) {
            assert_eq!(result.outcome, VerbOutcome::Pass);
        }
        assert!(vcs.wrote.borrow().is_empty());
        let [committed, pushed] = both(&vcs, &Fixed::default(), false);
        assert_eq!(*vcs.wrote.borrow(), ["commit", "push"]);
        assert_eq!(committed.actions[1].detail, "added a");
        assert_eq!(pushed.actions[0].detail, "main to origin");
        assert_eq!(pushed.actions.len(), LISTED_COMMITS + 2);
    }

    #[test]
    fn nothing_staged_is_an_error_unless_merging() {
        let mut vcs = Writing::default();
        let [committed, _] = both(&vcs, &Fixed::default(), false);
        assert_eq!(committed.outcome, VerbOutcome::Error);
        vcs.merging = true;
        vcs.fails = true;
        let [committed, _] = both(&vcs, &Fixed::default(), false);
        assert_eq!(committed.error.as_deref(), Some("git commit exited 1"));
        assert_eq!(committed.actions[0].action, "not-committed");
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

    struct Proj {
        files: Vec<&'static str>,
        npm: bool,
        code: Result<Option<i32>, String>,
        ran: RefCell<Vec<String>>,
    }

    impl Proj {
        fn new(files: &[&'static str]) -> Self {
            Proj {
                files: files.to_vec(),
                npm: false,
                code: Ok(Some(0)),
                ran: RefCell::new(Vec::new()),
            }
        }
    }

    impl Project for Proj {
        fn has(&self, name: &str) -> bool {
            self.files.contains(&name)
        }
        fn npm_test(&self) -> bool {
            self.npm
        }
        fn run(&self, runner: &Runner) -> Result<Option<i32>, String> {
            self.ran.borrow_mut().push(runner.line());
            self.code.clone()
        }
    }

    fn tin(extra: &[&str], dry_run: bool) -> TestInput {
        TestInput {
            extra: extra.iter().map(|a| a.to_string()).collect(),
            dry_run,
        }
    }

    #[test]
    fn test_runs_what_the_table_detects_and_nothing_else() {
        let mut project = Proj::new(&["Cargo.toml", "go.mod", "Makefile"]);
        project.npm = true;
        let done = test(&project, &tin(&[], false));
        assert_eq!(done.result.outcome, VerbOutcome::Pass);
        assert_eq!(
            *project.ran.borrow(),
            ["cargo test", "go test ./...", "npm test"]
        );
    }

    #[test]
    fn test_reports_failure_and_never_runs_on_a_dry_run() {
        let mut project = Proj::new(&["Cargo.toml"]);
        project.code = Ok(Some(101));
        let done = test(&project, &tin(&["--", "-q"], false));
        assert_eq!(done.result.outcome, VerbOutcome::Blocked);
        assert_eq!(done.result.actions[0].detail, "cargo test -- -q: exit 101");
        let project = Proj::new(&["Cargo.toml"]);
        let done = test(&project, &tin(&[], true));
        assert_eq!(done.result.outcome, VerbOutcome::Pass);
        assert_eq!(done.result.actions[0].action, "would-run");
        assert!(project.ran.borrow().is_empty());
    }

    #[test]
    fn test_with_no_runner_or_ambiguous_arguments_is_an_error() {
        let none = test(&Proj::new(&["Makefile"]), &tin(&[], false));
        assert_eq!(none.result.outcome, VerbOutcome::Error);
        let two = Proj::new(&["Cargo.toml", "go.mod"]);
        let done = test(&two, &tin(&["x"], false));
        assert_eq!(done.result.outcome, VerbOutcome::Error);
        assert!(two.ran.borrow().is_empty());
    }

    #[test]
    fn test_that_cannot_start_is_blocked() {
        let mut project = Proj::new(&["go.mod"]);
        project.code = Err("not found".into());
        let done = test(&project, &tin(&[], false));
        assert_eq!(done.result.outcome, VerbOutcome::Blocked);
    }

    struct Ev {
        repo: Result<Option<String>, String>,
        totals: Result<Option<Totals>, String>,
        lineage: Result<Option<Lineage>, String>,
    }

    impl Evidence for Ev {
        fn repo_id(&self) -> Result<Option<String>, String> {
            self.repo.clone()
        }
        fn totals(&self) -> Result<Option<Totals>, String> {
            self.totals.clone()
        }
        fn lineage(&self, _: Option<u64>) -> Result<Option<Lineage>, String> {
            self.lineage.clone()
        }
    }

    fn rin(kind: ReportKind) -> ReportInput {
        ReportInput {
            kind,
            since_secs: None,
        }
    }

    #[test]
    fn report_with_nothing_recorded_succeeds_and_names_what_is_missing() {
        let ev = Ev {
            repo: Ok(None),
            totals: Ok(None),
            lineage: Err("unreadable".into()),
        };
        let done = report(&ev, &rin(ReportKind::Summary));
        assert_eq!(done.result.outcome, VerbOutcome::Pass);
        let said = done.result.degraded.join("\n");
        for part in [
            "repo id",
            "telemetry",
            "lineage: unreadable",
            "plan 10",
            "plan 12",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        let note = done.result.actions.last().unwrap();
        assert!(note.detail.contains("not proof of compliance"));
    }

    #[test]
    fn report_says_what_it_counted_and_what_may_be_missing() {
        let ev = Ev {
            repo: Ok(Some("abc".into())),
            totals: Ok(Some(Totals {
                events: 3,
                dropped: 1,
                decisions: vec![("allow".into(), 2)],
                ..Totals::default()
            })),
            lineage: Ok(Some(Lineage {
                activities: 2,
                outcomes: vec![("allow".into(), 2)],
                rules: vec![("sec/eval".into(), 2)],
                lost: 4,
                pruned_before_secs: Some(90 * 86_400),
            })),
        };
        let done = report(&ev, &rin(ReportKind::Findings));
        let acts: Vec<_> = done
            .result
            .actions
            .iter()
            .map(|a| a.action.as_str())
            .collect();
        assert_eq!(acts, ["repo", "decisions", "modes", "rule", "note"]);
        let said = done.result.degraded.join("\n");
        assert!(said.contains("1 events were dropped") && said.contains("4 records"));
        assert!(said.contains("90 days"));
        // Architecture evidence has no provider, but is not asked for here.
        assert!(!said.contains("plan 10"));
    }
}
