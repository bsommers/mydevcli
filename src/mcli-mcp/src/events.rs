//! Proxied calls and withheld tools, on their way to the daemon (IF-05).

use std::path::Path;
use std::sync::Mutex;

use mcli_agent::client::{self, Failure};
use mcli_agent::lineage::{self, McpEvent, McpRecord};
use mcli_core::McliHome;

use crate::upstream::EventSink;

/// Holds events until the request that caused them can report what was lost.
#[derive(Default)]
pub(crate) struct Queue(Mutex<Vec<(McpEvent, String, String)>>);

impl Queue {
    fn push(&self, event: McpEvent, server: &str, tool: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((event, server.into(), tool.into()));
    }

    pub fn take(&self) -> Vec<(McpEvent, String, String)> {
        std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl EventSink for Queue {
    fn tool_invoked(&self, server: &str, tool: &str) {
        self.push(McpEvent::Invoked, server, tool);
    }

    fn tool_withheld(&self, server: &str, tool: &str) {
        self.push(McpEvent::Withheld, server, tool);
    }
}

/// Sends with `send`, starting the daemon once if nothing answers. Returns what
/// could not be recorded, which is also counted (G6). Blocks.
pub(crate) fn deliver(
    home: &McliHome,
    start_agent: &dyn Fn(),
    send: impl Fn() -> Result<Vec<String>, Failure>,
) -> Vec<String> {
    let answer = match send() {
        Err(Failure::Unreachable(_)) => {
            start_agent();
            send()
        }
        answer => answer,
    };
    answer.unwrap_or_else(|_| {
        lineage::note_missed(home, 1);
        vec!["lineage".into(), "telemetry".into()]
    })
}

/// Records each queued event. Blocks.
pub(crate) fn record(
    home: &McliHome,
    start_agent: &dyn Fn(),
    events: Vec<(McpEvent, String, String)>,
    workspace: &Path,
    surface: &str,
) -> Vec<String> {
    let mut degraded = Vec::new();
    for (event, server, tool) in events {
        let record = McpRecord {
            workspace_root: workspace.to_string_lossy().into_owned(),
            surface: surface.into(),
            event,
            server,
            tool,
        };
        let lost = deliver(home, start_agent, || client::record_mcp(home, &record));
        for name in lost {
            if !degraded.contains(&name) {
                degraded.push(name);
            }
        }
    }
    degraded
}
