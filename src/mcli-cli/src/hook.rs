//! The shim: turn one native hook call into a request, ask the agent, and apply
//! the answer. No async runtime and no policy here.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mcli_agent::client::{self, Failure};
use mcli_agent::fallback;
use mcli_agent::lineage::{self, CommitRecord};
pub(crate) use mcli_agent::writes::ids;
use mcli_contracts::{Actor, HookEvalRequest, HookEvalResponse, Payload, Trigger};
use mcli_core::{Decision, Env, McliHome};
use mcli_domain::fallback::{also_unchecked, unchecked, FailAction};

use crate::adapters::{self, describe, git, AdapterError, AdapterOutput, AssistantAdapter};
use crate::{patches, Outcome};

/// How long a hook waits for a daemon it has started.
const START_WAIT: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(5);
/// Hook input wraps a file's content in JSON, so it is allowed more than one.
const MAX_INPUT: u64 = 2 * mcli_contracts::MAX_DOCUMENT_BYTES as u64;
/// Blocks in git and, unlike 1, in Claude Code.
const BLOCK: u8 = 2;

enum Event {
    PreCommit,
    PrePush,
    PostCommit,
    Assistant(Box<dyn AssistantAdapter>),
}

fn event(env: &dyn Env, name: &str) -> Option<Event> {
    match name {
        "git:pre-commit" => Some(Event::PreCommit),
        "git:pre-push" => Some(Event::PrePush),
        "git:post-commit" => Some(Event::PostCommit),
        _ => {
            let (harness, phase) = name.strip_prefix("ai:")?.split_once(':')?;
            let adapter = adapters::REGISTRY.iter().find(|a| a.name == harness)?;
            matches!(phase, "pre" | "post").then(|| Event::Assistant((adapter.new)(env)))
        }
    }
}

/// Non-empty asks a git hook to only record what bypassable rules find.
pub(crate) const BYPASS: &str = "MCLI_BYPASS_REASON";

/// `--home` outranks the environment, so an installed hook cannot be redirected.
pub(crate) struct Pinned<'a>(pub(crate) Option<&'a Path>, pub(crate) &'a dyn Env);

impl Env for Pinned<'_> {
    fn var(&self, key: &str) -> Option<OsString> {
        match self.0 {
            Some(home) if key == "MCLI_HOME" => Some(home.into()),
            _ => self.1.var(key),
        }
    }
}

/// A failure of the shim itself must block, not pass for success.
pub fn run(env: &dyn Env, home: Option<&Path>, name: &str, args: &[String]) -> Outcome {
    let failed = |why: &str| Outcome {
        code: BLOCK,
        stdout: String::new(),
        stderr: format!("mcli: {why}\n"),
    };
    let Some(event) = event(env, name) else {
        return failed("unknown hook event");
    };
    let home = match McliHome::resolve(&Pinned(home, env)) {
        Ok(home) => home,
        Err(e) => return failed(&e.to_string()),
    };
    // The default hook prints the panic message, which may quote a file.
    std::panic::set_hook(Box::new(|_| {}));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match event {
        Event::Assistant(adapter) => assistant(env, &home, adapter.as_ref()),
        Event::PreCommit => git_hook(env, &home, Trigger::PreCommit, args),
        Event::PrePush => git_hook(env, &home, Trigger::PrePush, args),
        Event::PostCommit => post_commit(&home),
    }));
    match ran {
        Ok(out) => Outcome {
            code: out.code,
            stdout: out.stdout,
            stderr: out.stderr,
        },
        Err(_) => failed("internal error; the action was not checked"),
    }
}

fn input() -> Result<Vec<u8>, AdapterError> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AdapterError(format!("cannot read the hook input: {e}")))?;
    if bytes.len() as u64 > MAX_INPUT {
        return Err(AdapterError("the hook input is too large".into()));
    }
    Ok(bytes)
}

fn assistant(env: &dyn Env, home: &McliHome, adapter: &dyn AssistantAdapter) -> AdapterOutput {
    // Only after a tool has run does the file hold what the patch was made from.
    let mut written_in = None;
    let response = match input().and_then(|bytes| adapter.parse(&bytes)) {
        Ok(request) => {
            if request.trigger == Trigger::PostToolUse {
                written_in = Some(request.workspace_root.clone());
            }
            let action = action(home, Path::new(&request.workspace_root));
            ask(home, &request, false).unwrap_or_else(|why| unchecked(action, &why.to_string()))
        }
        Err(AdapterError(why)) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            unchecked(action(home, &project_root(&cwd)), &why)
        }
    };
    let note = written_in.and_then(|root| keep_patch(env, home, &root, &response));
    adapter.render(&response, note.as_deref())
}

/// Saves a response's patch for `mcli patch apply` and says how to use it.
/// Failing to save changes nothing about the decision.
pub(crate) fn keep_patch(
    env: &dyn Env,
    home: &McliHome,
    root: &str,
    response: &HookEvalResponse,
) -> Option<String> {
    let patch = response.patch.as_ref()?;
    Some(match patches::save(home, root, patch) {
        Ok(id) => {
            // Name the home when a plain `mcli` would look elsewhere.
            let elsewhere = McliHome::resolve(env).ok().as_ref() != Some(home);
            let prefix = if elsewhere {
                let path = home.root().to_string_lossy().replace('\'', "'\\''");
                format!("MCLI_HOME='{path}' ")
            } else {
                String::new()
            };
            format!("to apply it: {prefix}mcli patch apply {id}")
        }
        Err(e) => format!("the patch could not be saved ({e})"),
    })
}

fn git_hook(env: &dyn Env, home: &McliHome, trigger: Trigger, args: &[String]) -> AdapterOutput {
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = worktree(&cwd);
    let action = action(home, &root);
    let changes = match trigger {
        Trigger::PrePush => input().and_then(|bytes| {
            let remote = args.first().map(String::as_str).unwrap_or_default();
            git::pushed(&root, remote, &String::from_utf8_lossy(&bytes))
        }),
        _ => git::staged(&root),
    };
    let response = match changes {
        Ok(changes) => {
            let reason = env.var(BYPASS).filter(|reason| !reason.is_empty());
            let bypass = reason.is_some();
            if let Some(reason) = reason {
                keep_reason(home, trigger, &root, &reason.to_string_lossy());
            }
            let actor = Actor {
                surface: "git".into(),
                surface_version: String::new(),
                session_id: None,
            };
            check(home, actor, trigger, &root, action, changes, bypass)
        }
        Err(AdapterError(why)) => unchecked(action, &why),
    };
    let note = keep_patch(env, home, &root.to_string_lossy(), &response);
    let text = describe(&response, note.as_deref());
    let mut stderr = String::new();
    if response.decision != Decision::Allow {
        stderr.push_str("mcli did not allow this.\n");
    }
    if !text.is_empty() {
        stderr.extend(text.lines().map(|line| format!("mcli: {line}\n")));
    }
    AdapterOutput {
        code: u8::from(response.decision != Decision::Allow),
        stderr,
        ..Default::default()
    }
}

/// Longest reason kept, in characters.
const MAX_REASON: usize = 500;
/// The log stops growing here; a bypass still works.
const MAX_REASON_LOG: u64 = 1 << 20;

/// Write down why a check was skipped, in a file of the owner's alone. The
/// reason is never sent anywhere. Failing to keep it does not stop the hook.
fn keep_reason(home: &McliHome, trigger: Trigger, root: &Path, reason: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = home.root().join("bypass-reasons.jsonl");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_REASON_LOG) {
        eprintln!("mcli: the bypass reason log is full; this reason was not kept");
        return;
    }
    let reason: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_REASON)
        .collect();
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = serde_json::json!({
        "at": at,
        "trigger": format!("{trigger:?}"),
        "workspace": root.to_string_lossy(),
        "reason": reason,
    });
    let written = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| writeln!(f, "{line}"));
    if let Err(e) = written {
        eprintln!("mcli: the bypass reason could not be kept ({e})");
    }
}

/// Link the commit just made to its file versions (plan 13). The commit is
/// done, so nothing here fails it; what is not recorded is counted and said.
fn post_commit(home: &McliHome) -> AdapterOutput {
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = worktree(&cwd);
    let lost = |n: u64| {
        lineage::note_missed(home, n);
        AdapterOutput {
            stderr: "mcli: the lineage of this commit was not fully recorded\n".into(),
            ..Default::default()
        }
    };
    let Ok(commit) = git::committed(&root) else {
        return lost(1);
    };
    if commit.files.is_empty() && commit.skipped == 0 {
        return AdapterOutput::default();
    }
    let record = CommitRecord {
        workspace_root: root.to_string_lossy().into_owned(),
        commit: commit.id,
        files: commit.files,
    };
    let answer = match client::record_commit(home, &record) {
        Err(Failure::Unreachable(_)) => {
            start(home);
            client::record_commit(home, &record)
        }
        answer => answer,
    };
    match answer {
        Err(_) => lost(record.files.len() as u64 + commit.skipped),
        Ok(_) if commit.skipped > 0 => lost(commit.skipped),
        Ok(degraded) if !degraded.is_empty() => AdapterOutput {
            stderr: "mcli: lineage records are being lost\n".into(),
            ..Default::default()
        },
        Ok(_) => AdapterOutput::default(),
    }
}

/// One verdict on `changes`; `actor` names who is asking. The hooks and
/// the verbs both come through here, so they cannot disagree.
pub(crate) fn check(
    home: &McliHome,
    actor: Actor,
    trigger: Trigger,
    root: &Path,
    action: FailAction,
    changes: git::Changes,
    bypass: bool,
) -> HookEvalResponse {
    let (request_id, trace_id) = ids();
    let mut request = HookEvalRequest {
        api_version: "v1".into(),
        request_id,
        trace_id,
        trigger,
        workspace_root: root.to_string_lossy().into_owned(),
        actor,
        payload: Payload::Git {
            staged: changes.staged.clone(),
        },
    };
    let mut missed = changes.unsendable;
    let mut answer = ask(home, &request, bypass);
    // The agent refuses a whole request for one symlink that leaves the repo.
    // Check the rest, and treat the symlinks as unchecked.
    if matches!(answer, Err(Failure::Refused(_))) && !changes.symlinks.is_empty() {
        let (links, rest): (Vec<_>, Vec<_>) = changes
            .staged
            .into_iter()
            .partition(|f| changes.symlinks.contains(&f.path));
        missed.extend(links.into_iter().map(|f| f.path));
        request.payload = Payload::Git { staged: rest };
        answer = ask(home, &request, bypass);
    }
    let mut response = answer.unwrap_or_else(|why| unchecked(action, &why.to_string()));
    if !missed.is_empty() {
        also_unchecked(&mut response, action, &missed.join(", "));
    }
    response
}

/// One evaluation, starting the daemon if nothing answers.
fn ask(
    home: &McliHome,
    request: &HookEvalRequest,
    bypass: bool,
) -> Result<HookEvalResponse, Failure> {
    let evaluate = match bypass {
        true => client::evaluate_bypassing,
        false => client::evaluate,
    };
    match evaluate(home, request) {
        Err(Failure::Unreachable(_)) => {
            start(home);
            evaluate(home, request)
        }
        answer => answer,
    }
}

pub(crate) fn start(home: &McliHome) {
    if UnixStream::connect(home.socket()).is_ok() {
        return;
    }
    let Ok(mut child) = crate::cmd::agent::spawn(home) else {
        return;
    };
    let until = Instant::now() + START_WAIT;
    while Instant::now() < until && UnixStream::connect(home.socket()).is_err() {
        // One that failed will never listen.
        if child
            .try_wait()
            .is_ok_and(|s| s.is_some_and(|s| !s.success()))
        {
            break;
        }
        std::thread::sleep(POLL);
    }
}

pub(crate) fn action(home: &McliHome, root: &Path) -> FailAction {
    fallback::load(home).action(root)
}

/// The nearest ancestor holding `.git`, else the directory itself; canonical.
pub(crate) fn project_root(dir: &Path) -> PathBuf {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let root = dir.ancestors().find(|a| a.join(".git").exists());
    root.unwrap_or(&dir).to_path_buf()
}

/// What git itself calls the top of the worktree; a bare repository has none,
/// and git runs its hooks in the git directory.
pub(crate) fn worktree(cwd: &Path) -> PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output();
    let top = out.ok().filter(|o| o.status.success()).and_then(|o| {
        let line = o.stdout.strip_suffix(b"\n")?.to_vec();
        Some(PathBuf::from(OsString::from_vec(line)))
    });
    let dir = top.unwrap_or_else(|| cwd.to_path_buf());
    dir.canonicalize().unwrap_or(dir)
}
