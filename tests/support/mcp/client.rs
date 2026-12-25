//! A real MCP client over an in-memory pipe, and a stand-in daemon.
#![allow(dead_code, deprecated)] // Roots are deprecated in the newest protocol.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcli_core::McliHome;
use mcli_mcp::rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
    ListRootsResult, Root,
};
use mcli_mcp::rmcp::service::{NotificationContext, RequestContext, RunningService};
use mcli_mcp::rmcp::{ClientHandler, ErrorData, RoleClient, ServiceExt};
use mcli_mcp::{Config, McliServer};
use serde_json::{json, Value};
use tokio::sync::mpsc;

pub struct Client {
    roots: Vec<String>,
    changed: mpsc::UnboundedSender<()>,
}

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        let capabilities = match self.roots.is_empty() {
            true => ClientCapabilities::default(),
            false => ClientCapabilities::builder().enable_roots().build(),
        };
        ClientConfig::new(capabilities, Implementation::new("claude-code", "1"))
    }

    fn list_roots(
        &self,
        _: RequestContext<RoleClient>,
    ) -> impl std::future::Future<Output = Result<ListRootsResult, ErrorData>> + Send + '_ {
        let roots = self.roots.iter().map(|r| Root::new(r.clone())).collect();
        std::future::ready(Ok(ListRootsResult::new(roots)))
    }

    fn on_tool_list_changed(
        &self,
        _: NotificationContext<RoleClient>,
    ) -> impl std::future::Future<Output = ()> + Send + '_ {
        let _ = self.changed.send(());
        std::future::ready(())
    }
}

pub struct Session {
    pub client: RunningService<RoleClient, Client>,
    changed: mpsc::UnboundedReceiver<()>,
}

struct Only(std::ffi::OsString);

impl mcli_core::Env for Only {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone())
    }
}

/// A server configuration for the workspace `cwd`, with no daemon to start.
pub fn config(home: &Path, cwd: &Path) -> Config {
    let home = McliHome::resolve(&Only(home.into())).unwrap();
    let mut config = Config::new(home, cwd.to_path_buf());
    config.watch_every = Duration::from_millis(50);
    config
}

pub async fn connect(config: Config, roots: &[&Path]) -> Session {
    let server = McliServer::new(config).unwrap();
    let (near, far) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move { mcli_mcp::serve(server, near).await });
    let (send, changed) = mpsc::unbounded_channel();
    let client = Client {
        roots: roots
            .iter()
            .map(|r| format!("file://{}", r.display()))
            .collect(),
        changed: send,
    };
    Session {
        client: client.serve(far).await.unwrap(),
        changed,
    }
}

impl Session {
    pub async fn tools(&self) -> Vec<String> {
        let tools = self.client.list_all_tools().await.unwrap();
        tools.iter().map(|t| t.name.to_string()).collect()
    }

    pub async fn call(&self, name: &str, arguments: Value) -> CallToolResult {
        let mut request = CallToolRequestParams::new(name.to_string());
        request.arguments = arguments.as_object().cloned();
        self.client.call_tool(request).await.unwrap()
    }

    /// The structured answer of a call that must succeed.
    pub async fn ok(&self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments).await;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        result.structured_content.expect("structured content")
    }

    /// The message of a call that must fail as a tool error.
    pub async fn refused(&self, name: &str, arguments: Value) -> String {
        let result = self.call(name, arguments).await;
        assert_eq!(result.is_error, Some(true), "{result:?}");
        serde_json::to_value(&result).unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub async fn expect_change(&mut self) {
        tokio::time::timeout(Duration::from_secs(5), self.changed.recv())
            .await
            .expect("a tool list change notification")
            .unwrap();
    }

    /// Forget what has arrived, after a quiet moment.
    pub async fn settle(&mut self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        while self.changed.try_recv().is_ok() {}
    }
}

/// `(path, body)` of each request to a daemon that allows, records and accepts.
/// Evaluations are answered but not listed. It approves no upstream server.
pub fn daemon(home: &Path) -> Arc<Mutex<Vec<(String, Value)>>> {
    let org = r#"{"state":"none","servers":[]}"#;
    daemon_with_org(home, Arc::new(Mutex::new(org.to_owned())))
}

/// As [`daemon`], answering `GET /v1/org/mcp` with the text now in `org`. Those
/// requests are not listed either.
pub fn daemon_with_org(home: &Path, org: Arc<Mutex<String>>) -> Arc<Mutex<Vec<(String, Value)>>> {
    std::fs::create_dir_all(home.join("run")).unwrap();
    let listener = UnixListener::bind(home.join("run/mcli.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut bytes = Vec::new();
            let mut chunk = [0; 4096];
            let (path, body) = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                bytes.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&bytes);
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    if body.len() >= length || n == 0 {
                        let path = head.split_whitespace().nth(1).unwrap_or_default();
                        break (path.to_owned(), body.to_owned());
                    }
                }
                assert!(n > 0, "incomplete request");
            };
            let answer = match &*path {
                "/v1/org/mcp" => org.lock().unwrap().clone(),
                "/v1/hooks/evaluate" => json!({"api_version": "v1", "request_id": "r",
                    "decision": "allow", "mode": "enforce", "findings": [], "patch": null,
                    "remediation_pattern": null, "escalation": null, "degraded": [],
                    "config_revision": ""})
                .to_string(),
                _ => {
                    log.lock()
                        .unwrap()
                        .push((path, serde_json::from_str(&body).unwrap_or(Value::Null)));
                    json!({"degraded": []}).to_string()
                }
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    seen
}
