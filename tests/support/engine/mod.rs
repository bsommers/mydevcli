//! Rules, requests and snapshots shared by the engine tests.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use mcli_contracts::{Actor, Engine, HookEvalRequest, HookEvalResponse, Payload, Trigger};
use mcli_core::Mode;
use mcli_domain::host::{EvalContext, EvaluatorHost, HostLimits};
use mcli_domain::policy::{PolicySnapshot, RuleBody, RulePolicy};

pub const TS_SQL: &str = r#";; Query built by string concatenation
(call_expression
  function: (member_expression property: (property_identifier) @method)
  arguments: (arguments (binary_expression operator: "+") @violation)
  (#eq? @method "query"))
"#;
pub const PY_SQL: &str = r#"
(call function: (attribute attribute: (identifier) @method)
  arguments: (argument_list (binary_operator operator: "+") @violation)
  (#eq? @method "execute"))
"#;
pub const GO_SQL: &str = r#"
(call_expression function: (selector_expression field: (field_identifier) @method)
  arguments: (argument_list (binary_expression operator: "+") @violation)
  (#match? @method "^(Query|Exec|QueryRow)$"))
"#;
pub const TS_PII: &str = r#"
(call_expression function: (member_expression object: (identifier) @o)
  arguments: (arguments [(identifier) (member_expression)] @violation)
  (#match? @o "^(console|logger)$") (#match? @violation "(ssn|email|password)"))
"#;
pub const PY_PII: &str = r#"
(call function: (attribute object: (identifier) @o)
  arguments: (argument_list [(identifier) (attribute)] @violation)
  (#match? @o "^(logging|logger)$") (#match? @violation "(ssn|email|password)"))
"#;
pub const GO_PII: &str = r#"
(call_expression function: (selector_expression operand: (identifier) @o)
  arguments: (argument_list [(identifier) (selector_expression)] @violation)
  (#match? @o "^(log|logger)$") (#match? @violation "(ssn|email|password|Email|SSN)"))
"#;

/// The golden pack's remediation.
pub const PARAMETERIZE: &str =
    include_str!("../../../contracts/fixtures/golden/pack/fixes/parameterize.yaml");
pub const GOLDEN_QUERY: &str =
    include_str!("../../../contracts/fixtures/golden/pack/rules/no-raw-sql.scm");

pub fn rule(language: &str, query: &str, fix: Option<&str>) -> RulePolicy {
    RulePolicy {
        evaluator: "treesitter".into(),
        body: Some(Arc::new(RuleBody {
            engine: Engine::Treesitter,
            language: Some(language.into()),
            source: query.as_bytes().to_vec(),
            remediation: fix.map(str::to_owned),
            reference: None,
            pack: "test@1.0.0".into(),
        })),
        ..RulePolicy::default()
    }
}

pub fn wasm_rule(wat: &str) -> RulePolicy {
    RulePolicy {
        evaluator: "wasm".into(),
        body: Some(Arc::new(RuleBody {
            engine: Engine::Wasm,
            language: None,
            source: wat::parse_str(wat).unwrap(),
            remediation: None,
            reference: None,
            pack: "test@1.0.0".into(),
        })),
        ..RulePolicy::default()
    }
}

pub fn with_mode(mut policy: RulePolicy, mode: Mode) -> RulePolicy {
    policy.mode = mode;
    policy
}

pub fn snapshot<S: Into<String>>(
    rules: impl IntoIterator<Item = (S, RulePolicy)>,
) -> Arc<PolicySnapshot> {
    Arc::new(PolicySnapshot {
        rules: rules.into_iter().map(|(id, r)| (id.into(), r)).collect(),
        ..PolicySnapshot::default()
    })
}

pub fn request(payload: Payload) -> HookEvalRequest {
    HookEvalRequest {
        api_version: "v1".into(),
        request_id: "r1".into(),
        trace_id: "0123456789abcdef0123456789abcdef".into(),
        trigger: Trigger::PreToolUse,
        workspace_root: "/work/shop".into(),
        actor: Actor {
            surface: "claude-code".into(),
            surface_version: "2.0".into(),
            session_id: None,
        },
        payload,
    }
}

pub fn write(path: &str, content: &str) -> HookEvalRequest {
    request(Payload::FileWrite {
        path: path.into(),
        content: content.into(),
    })
}

pub fn tool(name: &str, arguments: serde_json::Value) -> HookEvalRequest {
    request(Payload::ToolCall {
        tool_name: name.into(),
        arguments: arguments.as_object().unwrap().clone(),
    })
}

/// A host with a generous deadline, so slow test machines do not degrade.
pub fn host(snapshot: Arc<PolicySnapshot>) -> EvaluatorHost {
    host_within(snapshot, Duration::from_secs(5))
}

pub fn host_within(snapshot: Arc<PolicySnapshot>, deadline: Duration) -> EvaluatorHost {
    EvaluatorHost::new(
        mcli_engine::evaluators(),
        snapshot,
        HostLimits {
            deadline,
            workers: 32,
        },
    )
}

pub fn eval(snapshot: Arc<PolicySnapshot>, req: HookEvalRequest) -> HookEvalResponse {
    host(snapshot).evaluate(req)
}

pub fn context(snapshot: Arc<PolicySnapshot>) -> EvalContext {
    EvalContext {
        deadline: Instant::now() + Duration::from_secs(5),
        snapshot,
    }
}
