//! `POST /v1/patterns/inject` (plan 09). There is no `force` here: only a person
//! at the command line may replace a file that differs.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use axum::http::StatusCode;
use mcli_contracts::{HookEvalRequest, HookEvalResponse, Kind, PatternInjectRequest};
use mcli_core::McliHome;
use mcli_inject::{too_wide, workspace_root, Catalog, ErrorKind, InjectError};
use serde_json::{json, Value};

use crate::client::Failure;
use crate::lineage::InjectionRecord;
use crate::writes::Judge;

pub(crate) struct Refused {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl From<InjectError> for Refused {
    fn from(e: InjectError) -> Self {
        let (status, code) = match e.kind {
            ErrorKind::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ErrorKind::Invalid => (StatusCode::BAD_REQUEST, "invalid_request"),
            ErrorKind::Conflict => (StatusCode::CONFLICT, "conflict"),
            ErrorKind::Denied => (StatusCode::FORBIDDEN, "denied"),
            ErrorKind::Io => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        };
        Self {
            status,
            code,
            message: e.to_string(),
        }
    }
}

fn invalid(message: &str) -> Refused {
    Refused {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_request",
        message: message.into(),
    }
}

/// The answer, and what to record if something was written.
pub(crate) fn inject(
    home: &McliHome,
    body: &[u8],
    evaluate: impl Fn(&HookEvalRequest) -> Result<HookEvalResponse, Failure>,
) -> Result<(Value, Option<InjectionRecord>), Refused> {
    // The contract loader also reads YAML; this API is JSON only.
    if serde_json::from_slice::<serde::de::IgnoredAny>(body).is_err() {
        return Err(invalid("the request body is not JSON"));
    }
    let request = mcli_contracts::decode::<PatternInjectRequest>(Kind::InjectRequest, body)
        .map_err(|_| invalid("the request does not match the v1 schema"))?;
    let target = Path::new(&request.target_dir);
    let root = Some(target)
        .filter(|t| t.is_absolute())
        .and_then(workspace_root)
        .ok_or_else(|| invalid("target_dir must be an absolute path inside a repository"))?;
    let user_home = std::env::var_os("HOME").map(PathBuf::from);
    if too_wide(&root, user_home.as_deref()) {
        return Err(invalid(
            "the repository around target_dir is too wide to be a workspace",
        ));
    }
    let catalog = Catalog::load(home.root(), SystemTime::now())?;
    let plan = catalog.inject(
        &request.pattern_id,
        &request.params.unwrap_or_default(),
        &root,
        &request.target_dir,
    )?;
    let dry_run = request.dry_run.unwrap_or(false);
    let mut degraded = catalog.degraded.clone();
    let judge = Judge {
        home,
        root: &plan.root,
        surface: "mcli-agent",
    };
    let applied = match dry_run {
        true => None,
        false => Some(plan.apply(false, |path, content| {
            judge.judge(path, content, &evaluate, &mut degraded)
        })?),
    };
    let record = applied
        .as_ref()
        .filter(|a| a.changed)
        .map(|a| InjectionRecord::new(&plan, a, "mcli-agent"));
    let answer = json!({
        "pattern_id": plan.pattern_id,
        "version": plan.version,
        "dry_run": dry_run,
        "applied": applied.is_some(),
        "files": applied.as_ref().map_or(&plan.files, |a| &a.files),
        "degraded": degraded,
    });
    Ok((answer, record))
}
