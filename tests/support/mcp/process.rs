//! A real MCP client on `mcli mcp serve`, in a sandbox.
#![allow(dead_code)]

use std::path::Path;

use mcli_mcp::rmcp::model::CallToolRequestParams;
use mcli_mcp::rmcp::service::RunningService;
use mcli_mcp::rmcp::transport::TokioChildProcess;
use mcli_mcp::rmcp::{RoleClient, ServiceExt};
use serde_json::Value;

use crate::support::{Sandbox, MCLI};

/// Stops the daemon even when an assertion fails.
pub struct Agent(pub Sandbox);

impl Drop for Agent {
    fn drop(&mut self) {
        self.0.mcli(self.0.dir.path(), &["agent", "stop"], b"");
    }
}

pub async fn connect(
    sandbox: &Sandbox,
    cwd: &Path,
    extra: &[&str],
) -> RunningService<RoleClient, ()> {
    let mut command = tokio::process::Command::from(sandbox.command(MCLI));
    command.args(["mcp", "serve"]).args(extra).current_dir(cwd);
    let transport = TokioChildProcess::new(command).unwrap();
    ().serve(transport).await.unwrap()
}

/// The result of a call, as it is on the wire.
pub async fn call(client: &RunningService<RoleClient, ()>, name: &str, args: Value) -> Value {
    let mut request = CallToolRequestParams::new(name.to_string());
    request.arguments = args.as_object().cloned();
    serde_json::to_value(client.call_tool(request).await.unwrap()).unwrap()
}
