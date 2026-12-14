//! 08-TC-03: what `MCLI_BYPASS_REASON` reaches, over the real socket.

use std::ffi::OsString;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::Arc;

use mcli_agent::auth::SystemPeer;
use mcli_agent::client;
use mcli_agent::server::{serve, ServerConfig, MAX_BODY};
use mcli_contracts::{
    Actor, Finding as Report, HealthReport, HealthStatus, HookEvalRequest, Payload, Severity,
    Trigger,
};
use mcli_core::{Decision, Env, McliHome};
use mcli_domain::host::{EvalContext, EvalError, Evaluator, EvaluatorHost, HostLimits};
use mcli_domain::policy::{Finding, PolicySnapshot, RulePolicy};

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

/// Reports every rule of the snapshot it is given.
struct All;

impl Evaluator for All {
    fn id(&self) -> &str {
        "all"
    }
    fn evaluate(&self, _: &HookEvalRequest, ctx: &EvalContext) -> Result<Vec<Finding>, EvalError> {
        Ok(ctx
            .snapshot
            .rules
            .keys()
            .map(|id| Finding {
                report: Report {
                    rule_id: id.clone(),
                    severity: Severity::High,
                    message: "found".into(),
                    path: None,
                    line: None,
                    concepts: Vec::new(),
                },
                verdict: Decision::Deny,
                patch: None,
                escalation: None,
            })
            .collect())
    }
    fn health(&self) -> HealthReport {
        HealthReport {
            component_id: "all".into(),
            interface_id: None,
            status: HealthStatus::Healthy,
            reason: None,
            since: "2026-01-01T00:00:00Z".into(),
            counters: Default::default(),
            detail: Default::default(),
        }
    }
}

fn request(workspace: &std::path::Path, trigger: Trigger) -> HookEvalRequest {
    HookEvalRequest {
        api_version: "v1".into(),
        request_id: "r1".into(),
        trace_id: "0".repeat(32),
        trigger,
        workspace_root: workspace.to_string_lossy().into_owned(),
        actor: Actor {
            surface: "git".into(),
            surface_version: String::new(),
            session_id: None,
        },
        payload: Payload::Git { staged: Vec::new() },
    }
}

#[test]
fn only_a_git_hook_and_only_bypassable_rules() {
    let dir = tempfile::tempdir().unwrap();
    let home = McliHome::resolve(&OneVar(dir.path().into())).unwrap();
    home.ensure().unwrap();
    let mut snapshot = PolicySnapshot::default();
    for (id, bypassable) in [("dom/soft", true), ("sec/hard", false)] {
        snapshot.rules.insert(
            id.into(),
            RulePolicy {
                evaluator: "all".into(),
                bypassable,
                ..RulePolicy::default()
            },
        );
    }
    let host = EvaluatorHost::new(
        vec![Arc::new(All)],
        Arc::new(snapshot),
        HostLimits::default(),
    );
    let listener = UnixListener::bind(home.socket()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = ServerConfig {
        peers: Arc::new(SystemPeer),
        uid: rustix::process::geteuid().as_raw(),
        host: Arc::new(host),
        max_body: MAX_BODY,
    };
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = tokio::net::UnixListener::from_std(listener).unwrap();
            serve(listener, config, std::future::pending()).await
        })
    });

    let rules = |response: &mcli_contracts::HookEvalResponse| -> Vec<String> {
        response
            .findings
            .iter()
            .map(|f| f.rule_id.clone())
            .collect()
    };
    let commit = request(dir.path(), Trigger::PreCommit);
    let plain = client::evaluate(&home, &commit).ok().unwrap();
    assert_eq!(rules(&plain), ["dom/soft", "sec/hard"]);

    let bypassed = client::evaluate_bypassing(&home, &commit).ok().unwrap();
    assert_eq!(rules(&bypassed), ["sec/hard"]);
    assert_eq!(bypassed.decision, plain.decision, "still blocked");
    assert!(bypassed.degraded.contains(&"bypassed".to_string()));

    // An assistant's own hook gains nothing by asking.
    let tool = request(dir.path(), Trigger::PreToolUse);
    let asked = client::evaluate_bypassing(&home, &tool).ok().unwrap();
    assert_eq!(rules(&asked), ["dom/soft", "sec/hard"]);
    assert!(asked.degraded.is_empty());
}
