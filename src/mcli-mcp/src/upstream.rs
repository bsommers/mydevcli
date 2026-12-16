//! The upstream multiplexer: the tools of approved MCP servers, offered as
//! `<server>__<tool>`.
//!
//! The approved list is the whole authority. Nothing here reads a
//! configuration file; the caller builds [`ApprovedServer`] values from signed
//! org configuration, and replaces the list when that changes. What an upstream sends back is data: it is bounded,
//! compared with the approved digest and passed on, never acted on.

mod approved;
mod connection;
mod pinned;

use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError, RwLock};

use rmcp::model::{CallToolRequestParams, CallToolResult, JsonObject, Tool};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinSet;

pub use approved::{
    file_digest, tool_digest, ApprovedServer, ApprovedTool, ConfigError, Transport,
};
use connection::Connection;
#[doc(hidden)]
pub use pinned::pinned_command;

/// Receives the events the daemon records. Names only: there is no way to hand
/// it a call's arguments or result (G5).
pub trait EventSink: Send + Sync {
    /// `mcp.tool_invoked`: a call was sent to the server.
    fn tool_invoked(&self, server: &str, tool: &str);
    /// An approved tool was not offered or not called.
    fn tool_withheld(&self, server: &str, tool: &str);
}

/// Where bearer tokens for HTTP servers come from.
pub trait TokenSource: Send + Sync {
    fn token(&self, server: &str) -> Option<String>;
}

/// For servers that need no token.
pub struct NoTokens;

impl TokenSource for NoTokens {
    fn token(&self, _: &str) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithheldReason {
    /// Description or input schema differs from the approved digest.
    Changed,
    /// The input schema does not describe an object.
    BadSchema,
    /// The namespaced name is not one assistants accept.
    BadName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withheld {
    pub server: String,
    pub tool: String,
    pub reason: WithheldReason,
}

#[derive(Debug, Default)]
pub struct Listing {
    /// Name, description and input schema only, all covered by the digest.
    pub tools: Vec<Tool>,
    pub withheld: Vec<Withheld>,
    /// Servers that could not be listed, so that nothing is silently missing.
    pub unavailable: Vec<UpstreamError>,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum UpstreamError {
    #[error("no approved tool has this name")]
    NotApproved,
    #[error("{server}: tool {tool} is withheld until it is approved again")]
    Withheld { server: String, tool: String },
    #[error("{server}: no answer in time")]
    Timeout { server: String },
    #[error("{server}: not reachable or not speaking MCP")]
    Unavailable { server: String },
    #[error("{server}: not started: {reason}")]
    Start {
        server: String,
        reason: &'static str,
    },
    #[error("{server}: answer is larger than {limit} bytes")]
    OutputTooLarge { server: String, limit: usize },
    #[error("{server}: the server refused the request: {message}")]
    Rejected { server: String, message: String },
}

impl UpstreamError {
    /// The server at fault; empty for [`UpstreamError::NotApproved`].
    pub fn server(&self) -> &str {
        match self {
            UpstreamError::NotApproved => "",
            UpstreamError::Withheld { server, .. }
            | UpstreamError::Timeout { server }
            | UpstreamError::Unavailable { server }
            | UpstreamError::Start { server, .. }
            | UpstreamError::OutputTooLarge { server, .. }
            | UpstreamError::Rejected { server, .. } => server,
        }
    }
}

struct Server {
    approved: ApprovedServer,
    /// The server id as it appears in tool names.
    prefix: String,
    connection: Mutex<Option<Arc<Connection>>>,
}

/// By tool-name prefix.
type Servers = BTreeMap<String, Arc<Server>>;

struct Inner {
    servers: RwLock<Servers>,
    tokens: Arc<dyn TokenSource>,
    events: Arc<dyn EventSink>,
    /// Bumped when the approved list is replaced, or a connected server says
    /// its tool list changed.
    changed: watch::Sender<()>,
}

/// Connections to the approved servers, opened on first use and reopened after
/// one dies. Must be used inside a Tokio runtime.
pub struct Upstreams {
    inner: Arc<Inner>,
}

impl Upstreams {
    /// Refuses the whole list if one entry is unsafe or two names collide.
    pub fn new(
        approved: Vec<ApprovedServer>,
        tokens: Arc<dyn TokenSource>,
        events: Arc<dyn EventSink>,
    ) -> Result<Self, ConfigError> {
        Ok(Upstreams {
            inner: Arc::new(Inner {
                servers: RwLock::new(build(approved, &Servers::new())?),
                tokens,
                events,
                changed: watch::Sender::new(()),
            }),
        })
    }

    /// Puts another approved list in force for every later operation. A server
    /// whose entry is unchanged keeps its connection; any other is dropped,
    /// which stops a stdio child. A refused list leaves nothing approved.
    pub fn replace(&self, approved: Vec<ApprovedServer>) -> Result<(), ConfigError> {
        let mut servers = self
            .inner
            .servers
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let (next, outcome) = match build(approved, &servers) {
            Ok(next) => (next, Ok(())),
            Err(refused) => (Servers::new(), Err(refused)),
        };
        let same = next.len() == servers.len()
            && next
                .values()
                .zip(servers.values())
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            *servers = next;
            self.inner.changed.send_replace(());
        }
        outcome
    }

    /// Told each time the approved list is replaced by a different one, or a
    /// connected server announces that its tools changed.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.inner.changed.subscribe()
    }

    /// Which of the server ids a pack's `mcp_bindings` name are approved. A
    /// pack can point at a server; it cannot add one.
    pub fn suggested<'a>(&self, bindings: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let servers = self.inner.servers();
        bindings
            .into_iter()
            .filter(|id| servers.values().any(|s| s.approved.id == *id))
            .collect()
    }

    /// Asks every server at once, so a slow one delays the answer by its own
    /// timeout at most and hides no other.
    pub async fn list_tools(&self) -> Listing {
        let mut tasks = JoinSet::new();
        for (prefix, server) in self.inner.servers() {
            let inner = self.inner.clone();
            tasks.spawn(async move { (prefix, inner.list(&server).await) });
        }
        let mut answers = BTreeMap::new();
        while let Some(joined) = tasks.join_next().await {
            // A task only fails by panicking, which is a bug to surface.
            let (prefix, answer) = joined.expect("listing task");
            answers.insert(prefix, answer);
        }
        let mut listing = Listing::default();
        for answer in answers.into_values() {
            match answer {
                Ok((tools, withheld)) => {
                    listing.tools.extend(tools);
                    listing.withheld.extend(withheld);
                }
                Err(error) => listing.unavailable.push(error),
            }
        }
        listing
    }

    /// Calls a proxied tool by its namespaced name, within the server's
    /// timeout and output cap.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
    ) -> Result<CallToolResult, UpstreamError> {
        let (prefix, tool) = name.split_once("__").ok_or(UpstreamError::NotApproved)?;
        let server = self
            .inner
            .servers()
            .get(prefix)
            .cloned()
            .ok_or(UpstreamError::NotApproved)?;
        if !server.approved.tools.iter().any(|t| t.name == tool) {
            return Err(UpstreamError::NotApproved);
        }
        self.inner.call(&server, tool, arguments).await
    }
}

/// Checks `approved`, keeping each server of `current` whose entry is the same.
fn build(approved: Vec<ApprovedServer>, current: &Servers) -> Result<Servers, ConfigError> {
    let mut servers = Servers::new();
    for approved in approved {
        let prefix = approved.check()?;
        let id = approved.id.clone();
        let server = match current.get(&prefix) {
            Some(server) if server.approved == approved => server.clone(),
            _ => Arc::new(Server {
                approved,
                prefix: prefix.clone(),
                connection: Mutex::new(None),
            }),
        };
        if servers.insert(prefix, server).is_some() {
            return Err(ConfigError::Duplicate(id));
        }
    }
    Ok(servers)
}

impl Inner {
    /// The list in force now; an operation keeps the servers it started with.
    fn servers(&self) -> Servers {
        self.servers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn list(&self, server: &Server) -> Result<(Vec<Tool>, Vec<Withheld>), UpstreamError> {
        let listed = self
            .within(server, async {
                let connection = self.connect(server).await?;
                connection.verify(server, self.events.as_ref()).await
            })
            .await?;
        Ok((listed.tools, listed.withheld))
    }

    async fn call(
        &self,
        server: &Server,
        tool: &str,
        arguments: Option<JsonObject>,
    ) -> Result<CallToolResult, UpstreamError> {
        let id = &server.approved.id;
        let result = self
            .within(server, async {
                let connection = self.connect(server).await?;
                if !connection
                    .offers(server, tool, self.events.as_ref())
                    .await?
                {
                    return Err(UpstreamError::Withheld {
                        server: id.clone(),
                        tool: tool.to_owned(),
                    });
                }
                let mut request = CallToolRequestParams::new(tool.to_owned());
                request.arguments = arguments;
                self.events.tool_invoked(id, tool);
                connection
                    .peer()
                    .call_tool(request)
                    .await
                    .map_err(|e| connection::failure(server, e))
            })
            .await?;
        let limit = server.approved.max_output_bytes;
        match serde_json::to_vec(&result) {
            Ok(bytes) if bytes.len() <= limit => Ok(result),
            _ => Err(UpstreamError::OutputTooLarge {
                server: id.clone(),
                limit,
            }),
        }
    }

    /// Runs one operation under the server's deadline. A connection that timed
    /// out or broke is dropped, which stops a stdio child; the next operation
    /// starts afresh.
    async fn within<T>(
        &self,
        server: &Server,
        operation: impl std::future::Future<Output = Result<T, UpstreamError>>,
    ) -> Result<T, UpstreamError> {
        let outcome = tokio::time::timeout(server.approved.timeout, operation)
            .await
            .unwrap_or_else(|_| {
                Err(UpstreamError::Timeout {
                    server: server.approved.id.clone(),
                })
            });
        if matches!(
            outcome,
            Err(UpstreamError::Timeout { .. } | UpstreamError::Unavailable { .. })
        ) {
            server.connection.lock().await.take();
        }
        outcome
    }

    async fn connect(&self, server: &Server) -> Result<Arc<Connection>, UpstreamError> {
        let mut slot = server.connection.lock().await;
        if let Some(connection) = slot.as_ref().filter(|c| !c.is_closed()) {
            return Ok(connection.clone());
        }
        let changed = self.changed.clone();
        let connection = Connection::open(server, self.tokens.as_ref(), changed).await?;
        let connection = Arc::new(connection);
        *slot = Some(connection.clone());
        Ok(connection)
    }
}

/// Keeps upstream text short and printable before it reaches a message.
fn clipped(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}
