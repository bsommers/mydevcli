//! The approved servers, as the daemon reports them (ADR 0008). The daemon
//! alone reads and verifies the organisation bundle; anything short of a clear
//! `ok` from it approves nothing.

use std::time::Duration;

use mcli_agent::client::{self, Failure};
use mcli_contracts::{OrgMcpResponse, OrgMcpServer, OrgState, ServerTransport};
use mcli_core::McliHome;

use crate::upstream::{ApprovedServer, ApprovedTool, Transport};

/// The organisation's approvals could not be had, so there are none.
pub(crate) struct Unusable;

/// Asks `GET /v1/org/mcp`. With `start_agent`, a daemon that does not answer is
/// started and asked once more. Blocks.
pub(crate) fn fetch(
    home: &McliHome,
    start_agent: Option<&dyn Fn()>,
) -> Result<Vec<ApprovedServer>, Unusable> {
    let ask = || client::config(home, "GET", "/v1/org/mcp", b"");
    let answer = match (ask(), start_agent) {
        (Err(Failure::Unreachable(_)), Some(start)) => {
            start();
            ask()
        }
        (answer, _) => answer,
    };
    let response: OrgMcpResponse = answer
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or(Unusable)?;
    if response.state == OrgState::Strict {
        return Err(Unusable);
    }
    Ok(response.approved().iter().map(approved).collect())
}

fn approved(server: &OrgMcpServer) -> ApprovedServer {
    ApprovedServer {
        id: server.id.clone(),
        transport: match &server.transport {
            ServerTransport::Stdio {
                command,
                args,
                sha256,
            } => Transport::Stdio {
                command: command.into(),
                args: args.clone(),
                sha256: Some(sha256.clone()),
            },
            ServerTransport::Http { url } => Transport::Http { url: url.clone() },
        },
        tools: server
            .tools
            .iter()
            .map(|tool| ApprovedTool {
                name: tool.name.clone(),
                digest: tool.digest.clone(),
            })
            .collect(),
        timeout: Duration::from_millis(server.timeout_ms),
        // `Upstreams` caps what a listing may take; this caps a call.
        max_output_bytes: usize::try_from(server.max_output_bytes).unwrap_or(usize::MAX),
    }
}
