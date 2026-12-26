//! One live connection: starting it, and checking what it offers against the
//! approved list.

use std::collections::BTreeSet;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rmcp::model::{ClientCapabilities, ClientConfig, Implementation, PaginatedRequestParams, Tool};
use rmcp::service::{NotificationContext, Peer, RunningService, ServiceError};
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use tokio::sync::{watch, Mutex};

use super::approved::{self, is_name, tool_digest, Transport};
use super::pinned::pinned_command;
use super::{clipped, EventSink, Server, TokenSource, UpstreamError, Withheld, WithheldReason};

/// The most a listing may take in one message, however small the output cap.
const LISTING_BYTES: usize = 1024 * 1024;
const MAX_PAGES: usize = 20;
/// What a stdio server inherits; everything else, secrets included, stays here.
const INHERITED: [&str; 6] = [
    "PATH",
    "HOME",
    "LANG",
    "TMPDIR",
    "SystemRoot",
    "USERPROFILE",
];

/// Offers the server nothing: no sampling, roots or elicitation.
#[derive(Clone)]
struct Client {
    /// Set when the server says its tool list changed.
    stale: Arc<AtomicBool>,
    changed: watch::Sender<()>,
}

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("mcli", env!("CARGO_PKG_VERSION")),
        )
    }

    fn on_tool_list_changed(
        &self,
        _: NotificationContext<RoleClient>,
    ) -> impl std::future::Future<Output = ()> + Send + '_ {
        self.stale.store(true, Ordering::Release);
        self.changed.send_replace(());
        std::future::ready(())
    }
}

pub(super) struct Listed {
    pub tools: Vec<Tool>,
    pub withheld: Vec<Withheld>,
}

pub(super) struct Connection {
    service: RunningService<RoleClient, Client>,
    stale: Arc<AtomicBool>,
    /// The tools that passed the last check; `None` before the first.
    offered: Mutex<Option<BTreeSet<String>>>,
}

impl Connection {
    pub async fn open(
        server: &Server,
        tokens: &dyn TokenSource,
        changed: watch::Sender<()>,
    ) -> Result<Self, UpstreamError> {
        let id = &server.approved.id;
        let start = |reason| UpstreamError::Start {
            server: id.clone(),
            reason,
        };
        let unavailable = |_| UpstreamError::Unavailable { server: id.clone() };
        let limit = server
            .approved
            .max_output_bytes
            .clamp(LISTING_BYTES, approved::MAX_OUTPUT_BYTES);
        let stale = Arc::new(AtomicBool::new(false));
        let client = Client {
            stale: stale.clone(),
            changed,
        };
        let service = match &server.approved.transport {
            Transport::Stdio {
                command,
                args,
                sha256,
            } => {
                let mut process = match sha256 {
                    Some(pinned) => {
                        let (path, pinned) = (command.clone(), pinned.clone());
                        tokio::task::spawn_blocking(move || pinned_command(&path, &pinned))
                            .await
                            .unwrap_or(Err("the command could not be run"))
                            .map_err(start)?
                    }
                    None => tokio::process::Command::new(command),
                };
                process.args(args).env_clear().kill_on_drop(true);
                for name in INHERITED {
                    if let Some(value) = std::env::var_os(name) {
                        process.env(name, value);
                    }
                }
                // Not the repository the assistant happens to be in.
                if let Some(directory) = command.parent() {
                    process.current_dir(directory);
                }
                let (transport, _) = TokioChildProcess::builder(process)
                    .stderr(Stdio::null())
                    .max_line_length(limit)
                    .spawn()
                    .map_err(|_| start("the command could not be run"))?;
                client.serve(transport).await.map_err(unavailable)?
            }
            Transport::Http { url } => {
                let (url, loopback) =
                    approved::parse_url(url).ok_or_else(|| start("the URL is not allowed"))?;
                let mut http = reqwest::Client::builder()
                    .pool_max_idle_per_host(0)
                    // A redirect would take the token somewhere unapproved.
                    .redirect(reqwest::redirect::Policy::none());
                if loopback {
                    // A proxy variable must not take local traffic off the machine.
                    http = http.no_proxy();
                }
                let http = http
                    .build()
                    .map_err(|_| start("the HTTP client could not be built"))?;
                let mut config = StreamableHttpClientTransportConfig::with_uri(url.as_str());
                config.auth_header = tokens.token(id);
                config.max_json_response_size = limit;
                config.max_sse_event_size = limit;
                let transport = StreamableHttpClientTransport::with_client(http, config);
                client.serve(transport).await.map_err(unavailable)?
            }
        };
        Ok(Connection {
            service,
            stale,
            offered: Mutex::new(None),
        })
    }

    pub fn peer(&self) -> &Peer<RoleClient> {
        self.service.peer()
    }

    pub fn is_closed(&self) -> bool {
        self.service.is_transport_closed()
    }

    /// Whether `tool` may be called, listing first if nothing current is known.
    pub async fn offers(
        &self,
        server: &Server,
        tool: &str,
        events: &dyn EventSink,
    ) -> Result<bool, UpstreamError> {
        let stale = self.stale.load(Ordering::Acquire);
        if !stale {
            if let Some(offered) = self.offered.lock().await.as_ref() {
                return Ok(offered.contains(tool));
            }
        }
        let listed = self.verify(server, events).await?;
        let name = format!("{}__{tool}", server.prefix);
        Ok(listed.tools.iter().any(|t| t.name == name.as_str()))
    }

    /// Lists the server's tools and keeps those that match their approval.
    pub async fn verify(
        &self,
        server: &Server,
        events: &dyn EventSink,
    ) -> Result<Listed, UpstreamError> {
        self.stale.store(false, Ordering::Release);
        let mut listed = Listed {
            tools: Vec::new(),
            withheld: Vec::new(),
        };
        let mut offered = BTreeSet::new();
        let mut cursor = None;
        for _ in 0..MAX_PAGES {
            let request = PaginatedRequestParams::default().with_cursor(cursor);
            let page = self
                .peer()
                .list_tools(Some(request))
                .await
                .map_err(|e| failure(server, e))?;
            for tool in page.tools {
                let Some(approved) = server.approved.tools.iter().find(|a| a.name == tool.name)
                else {
                    continue;
                };
                match check(server, &approved.digest, tool) {
                    Ok(tool) => {
                        if offered.insert(approved.name.clone()) {
                            listed.tools.push(tool);
                        }
                    }
                    Err(reason) => {
                        events.tool_withheld(&server.approved.id, &approved.name);
                        listed.withheld.push(Withheld {
                            server: server.approved.id.clone(),
                            tool: approved.name.clone(),
                            reason,
                        });
                    }
                }
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        // A name sent twice, once altered, is not trusted either way.
        for withheld in &listed.withheld {
            if offered.remove(&withheld.tool) {
                let name = format!("{}__{}", server.prefix, withheld.tool);
                listed.tools.retain(|t| t.name != name.as_str());
            }
        }
        *self.offered.lock().await = Some(offered);
        Ok(listed)
    }
}

/// The tool as an assistant sees it: only what the digest covers, so titles,
/// annotations and output schemas are dropped.
fn check(server: &Server, digest: &str, tool: Tool) -> Result<Tool, WithheldReason> {
    let name = format!("{}__{}", server.prefix, tool.name);
    if !is_name(&name) {
        return Err(WithheldReason::BadName);
    }
    let description = tool.description.unwrap_or_default();
    let schema = serde_json::Value::Object((*tool.input_schema).clone());
    if tool_digest(&description, &schema) != digest {
        return Err(WithheldReason::Changed);
    }
    if schema["type"] != "object" {
        return Err(WithheldReason::BadSchema);
    }
    Ok(Tool::new(name, description, tool.input_schema))
}

pub(super) fn failure(server: &Server, error: ServiceError) -> UpstreamError {
    let id = server.approved.id.clone();
    let too_large = || UpstreamError::OutputTooLarge {
        server: id.clone(),
        limit: server.approved.max_output_bytes,
    };
    match error {
        ServiceError::ResponseTooLarge { .. } => too_large(),
        ServiceError::TransportSend(e)
            if matches!(
                e.error
                    .downcast_ref::<StreamableHttpError<reqwest::Error>>(),
                Some(StreamableHttpError::ResponseBodyTooLarge { .. })
            ) =>
        {
            too_large()
        }
        ServiceError::McpError(e) => UpstreamError::Rejected {
            server: id,
            message: clipped(&e.message),
        },
        ServiceError::Timeout { .. } => UpstreamError::Timeout { server: id },
        _ => UpstreamError::Unavailable { server: id },
    }
}
