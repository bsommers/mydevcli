//! The protocol adapter: local tools, proxied tools, and the notification that
//! the list changed.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mcli_agent::client;
use mcli_agent::lineage::InjectionRecord;
use mcli_agent::writes::{self, Judge};
use mcli_core::McliHome;
use mcli_inject::Action;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, MetaObject, PaginatedRequestParams, ProtocolVersion,
    ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{NotificationContext, Peer, RequestContext};
use rmcp::transport::IntoTransport;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::state::{Loaded, State};
use crate::upstream::{
    ApprovedServer, ConfigError, NoTokens, TokenSource, UpstreamError, Upstreams,
};
use crate::{admin, events, org, workspace};

/// How often the installed packs and configuration are looked at.
const WATCH_EVERY: Duration = Duration::from_secs(1);

/// Where the approved upstream servers come from.
pub enum Approved {
    /// The daemon's `GET /v1/org/mcp`, asked again before each use and while
    /// the session lasts (ADR 0008).
    Daemon,
    /// A list the embedding program vouches for; the daemon is not asked.
    Fixed(Vec<ApprovedServer>),
}

/// How a server is set up. Every field comes from the person or the signed
/// organisation configuration, never from a tool call.
pub struct Config {
    pub home: McliHome,
    /// Its repository is the workspace.
    pub cwd: PathBuf,
    /// The person's home directory, which is never a workspace.
    pub user_home: Option<PathBuf>,
    /// Offer `mcli_admin_*`.
    pub admin: bool,
    /// Approved servers from signed org configuration; nothing else is started.
    pub upstream: Approved,
    pub tokens: Arc<dyn TokenSource>,
    /// Starts the daemon when a record finds none.
    pub start_agent: Box<dyn Fn() + Send + Sync>,
    pub watch_every: Duration,
}

impl Config {
    /// No admin tools, the servers the daemon approves, no daemon start.
    pub fn new(home: McliHome, cwd: PathBuf) -> Self {
        Config {
            home,
            cwd,
            user_home: None,
            admin: false,
            upstream: Approved::Daemon,
            tokens: Arc::new(NoTokens),
            start_agent: Box::new(|| {}),
            watch_every: WATCH_EVERY,
        }
    }
}

struct Inner {
    home: McliHome,
    cwd: PathBuf,
    user_home: Option<PathBuf>,
    admin: bool,
    watch_every: Duration,
    start_agent: Box<dyn Fn() + Send + Sync>,
    upstream: Upstreams,
    /// Set when the daemon supplies the list; held for one refresh at a time,
    /// so that an older answer never replaces a newer one.
    org: Option<tokio::sync::Mutex<()>>,
    events: Arc<events::Queue>,
    state: State,
}

#[derive(Clone)]
pub struct McliServer {
    inner: Arc<Inner>,
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error(transparent)]
    Upstream(#[from] ConfigError),
    #[error("the MCP session did not start")]
    Start,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inject {
    pattern_id: String,
    #[serde(default)]
    params: Map<String, Value>,
    target_dir: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Explain {
    rule_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    key: String,
    value: Value,
}

/// A tool's answer: the value, or why it failed, for the assistant to read.
type Answer = Result<Value, String>;

fn parse<T: DeserializeOwned>(arguments: Option<JsonObject>) -> Result<T, String> {
    serde_json::from_value(Value::Object(arguments.unwrap_or_default()))
        .map_err(|e| format!("bad arguments: {e}"))
}

fn tool(
    name: &'static str,
    description: &'static str,
    properties: Value,
    required: &[&str],
) -> Tool {
    let schema = json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    });
    let schema = schema.as_object().cloned().unwrap_or_default();
    Tool::new(name, description, Arc::new(schema))
}

/// Sorted by name.
fn local_tools() -> Vec<Tool> {
    let text = json!({"type": "string"});
    vec![
        tool(
            "explain_finding",
            "Explain the rule behind a finding: its severity, mode and how to fix it.",
            json!({"rule_id": text}),
            &["rule_id"],
        ),
        tool(
            "inject_pattern",
            "Write the files of an installed, signed pattern into the workspace and record \
             them in mcli.lock. Files that differ are never overwritten.",
            json!({
                "pattern_id": text,
                "params": {"type": "object", "description": "Values named by list_patterns; \
                    one with no pattern there takes [A-Za-z0-9_.-]{1,64}"},
                "target_dir": {"type": "string", "description":
                    "Inside the workspace; its root if left out"},
                "dry_run": {"type": "boolean", "description": "Only say what would change"},
            }),
            &["pattern_id"],
        ),
        tool(
            "list_patterns",
            "List the patterns of the installed packs and their parameters.",
            json!({}),
            &[],
        ),
    ]
}

fn admin_tools() -> Vec<Tool> {
    vec![
        tool(
            "mcli_admin_config_explain",
            "Show the rules in force and which layer set each value.",
            json!({}),
            &[],
        ),
        tool(
            "mcli_admin_config_set",
            "Make one rule stricter on this machine. Nothing can be loosened.",
            json!({
                "key": {"type": "string", "description":
                    "rules.<rule id>.<mode|on_unavailable|bypassable|downgradable>"},
                "value": {"type": ["string", "boolean"]},
            }),
            &["key", "value"],
        ),
    ]
}

fn meta(entries: Vec<(&str, Value)>) -> Option<MetaObject> {
    let entries: JsonObject = entries
        .into_iter()
        .filter(|(_, v)| !v.as_array().is_some_and(Vec::is_empty))
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    (!entries.is_empty()).then_some(MetaObject(entries))
}

/// The assistant's name, as far as it is worth recording.
fn surface(peer: &Peer<RoleServer>) -> String {
    let name = peer.peer_info().map(|i| i.client_info.name.clone());
    name.unwrap_or_default().chars().take(64).collect()
}

async fn blocking<T: Send + 'static>(
    inner: &Arc<Inner>,
    work: impl FnOnce(&Inner) -> T + Send + 'static,
) -> Result<T, ErrorData> {
    let inner = inner.clone();
    tokio::task::spawn_blocking(move || work(&inner))
        .await
        .map_err(|_| ErrorData::internal_error("the tool failed", None))
}

impl Inner {
    fn loaded(&self) -> Result<Arc<Loaded>, String> {
        self.state.load().map_err(|e| e.to_string())
    }

    fn fingerprint(&self) -> String {
        match self.loaded() {
            Ok(loaded) => loaded.fingerprint.clone(),
            Err(why) => why,
        }
    }

    fn list_patterns(&self) -> Answer {
        let loaded = self.loaded()?;
        Ok(json!({"patterns": loaded.catalog.list(), "degraded": loaded.degraded}))
    }

    fn explain_finding(&self, rule_id: &str) -> Answer {
        let loaded = self.loaded()?;
        let rule = loaded
            .rules
            .rules
            .get(rule_id)
            .ok_or_else(|| format!("no rule {rule_id:?} is in force"))?;
        Ok(json!({
            "rule_id": rule_id,
            "severity": rule.severity,
            "mode": format!("{:?}", rule.mode).to_lowercase(),
            "on_unavailable": rule.on_unavailable,
            "bypassable": rule.bypassable,
            "triggers": rule.triggers,
            "concepts": rule.concepts,
            "remediation": rule.body.as_ref().and_then(|b| b.remediation.as_ref()),
            "remediation_pattern": rule.remediation_pattern,
            "degraded": loaded.degraded,
        }))
    }

    /// There is no `force`: only a person at the command line replaces a file.
    fn inject(&self, call: Inject, roots: &[PathBuf], surface: &str) -> Answer {
        let loaded = self.loaded()?;
        let target = call.target_dir.as_deref().unwrap_or(".");
        // A relative path means the first workspace only.
        let candidates = match std::path::Path::new(target).is_absolute() {
            true => roots,
            false => &roots[..roots.len().min(1)],
        };
        let mut refusal = None;
        let plan = candidates.iter().find_map(|root| {
            loaded
                .catalog
                .inject(&call.pattern_id, &call.params, root, target)
                .map_err(|e| refusal.get_or_insert(e.to_string()).clone())
                .ok()
        });
        let plan = plan.ok_or_else(|| {
            refusal
                .unwrap_or_else(|| "no workspace: start the server inside a repository".to_string())
        })?;
        let mut degraded = loaded.degraded.clone();
        let judge = Judge {
            home: &self.home,
            root: &plan.root,
            surface,
        };
        let ask = |request: &_| writes::ask(&self.home, &*self.start_agent, request);
        let applied = match call.dry_run {
            true => None,
            false => Some(
                plan.apply(false, |path, content| {
                    judge.judge(path, content, ask, &mut degraded)
                })
                .map_err(|e| e.to_string())?,
            ),
        };
        if let Some(applied) = applied.as_ref().filter(|a| a.changed) {
            let record = InjectionRecord::new(&plan, applied, surface);
            for lost in events::deliver(&self.home, &self.start_agent, || {
                client::record_injection(&self.home, &record)
            }) {
                if !degraded.contains(&lost) {
                    degraded.push(lost);
                }
            }
        }
        let files = applied.as_ref().map_or(&plan.files, |a| &a.files);
        Ok(json!({
            "pattern_id": plan.pattern_id,
            "version": plan.version,
            "dry_run": call.dry_run,
            "applied": applied.is_some(),
            "conflicts": files.iter().filter(|f| f.action == Action::Conflict).count(),
            "files": files,
            "degraded": degraded,
        }))
    }
}

impl McliServer {
    /// Fails if the approved list is unsafe. Must run inside a Tokio runtime.
    pub fn new(config: Config) -> Result<Self, ConfigError> {
        let events = Arc::new(events::Queue::default());
        let (fixed, org) = match config.upstream {
            Approved::Daemon => (Vec::new(), Some(Default::default())),
            Approved::Fixed(servers) => (servers, None),
        };
        let upstream = Upstreams::new(fixed, config.tokens, events.clone())?;
        let repo = workspace::of_cwd(&config.cwd, config.user_home.as_deref());
        Ok(McliServer {
            inner: Arc::new(Inner {
                state: State::new(config.home.clone(), repo),
                home: config.home,
                cwd: config.cwd,
                user_home: config.user_home,
                admin: config.admin,
                watch_every: config.watch_every,
                start_agent: config.start_agent,
                upstream,
                org,
                events,
            }),
        })
    }

    async fn roots(&self, peer: &Peer<RoleServer>) -> Vec<PathBuf> {
        workspace::all(&self.inner.cwd, self.inner.user_home.as_deref(), peer).await
    }

    /// The workspace a record or a repository configuration belongs to.
    async fn here(&self, peer: &Peer<RoleServer>) -> PathBuf {
        let roots = self.roots(peer).await;
        roots.into_iter().next().unwrap_or(self.inner.cwd.clone())
    }

    /// Records what the proxy queued; returns what was lost.
    async fn flush(&self, peer: &Peer<RoleServer>) -> Result<Vec<String>, ErrorData> {
        let queued = self.inner.events.take();
        if queued.is_empty() {
            return Ok(Vec::new());
        }
        let (root, surface) = (self.here(peer).await, surface(peer));
        blocking(&self.inner, move |inner| {
            events::record(&inner.home, &inner.start_agent, queued, &root, &surface)
        })
        .await
    }

    /// Brings the approved list up to date. Returns `org-config` when the
    /// organisation's approvals could not be had, so that no server is offered
    /// (G6). With `start`, a missing daemon is started.
    async fn refresh(&self, start: bool) -> Result<Option<&'static str>, ErrorData> {
        let Some(org) = &self.inner.org else {
            return Ok(None);
        };
        let _turn = org.lock().await;
        let fetched = blocking(&self.inner, move |i| {
            org::fetch(&i.home, start.then_some(&*i.start_agent))
        })
        .await?;
        let applied = match fetched {
            Ok(servers) => self.inner.upstream.replace(servers).is_ok(),
            Err(org::Unusable) => {
                let _ = self.inner.upstream.replace(Vec::new());
                false
            }
        };
        Ok((!applied).then_some("org-config"))
    }

    async fn proxy(
        &self,
        request: CallToolRequestParams,
        peer: &Peer<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let unapproved = self.refresh(true).await?;
        let outcome = self
            .inner
            .upstream
            .call_tool(&request.name, request.arguments)
            .await;
        let mut degraded = self.flush(peer).await?;
        degraded.extend(unapproved.map(String::from));
        let mut result = match outcome {
            Ok(result) => result,
            Err(UpstreamError::NotApproved) => return Err(unknown()),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
        };
        if let Some(lost) = meta(vec![("mcli/degraded", json!(degraded))]) {
            result
                .meta
                .get_or_insert_with(MetaObject::default)
                .0
                .extend(lost.0);
        }
        Ok(result)
    }

    async fn local(
        &self,
        request: CallToolRequestParams,
        peer: &Peer<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let arguments = request.arguments;
        let answer: Answer = match &*request.name {
            "list_patterns" => match parse::<Nothing>(arguments) {
                Ok(_) => blocking(&self.inner, Inner::list_patterns).await?,
                Err(why) => Err(why),
            },
            "explain_finding" => match parse::<Explain>(arguments) {
                Ok(call) => {
                    blocking(&self.inner, move |i| i.explain_finding(&call.rule_id)).await?
                }
                Err(why) => Err(why),
            },
            "inject_pattern" => match parse::<Inject>(arguments) {
                Ok(call) => {
                    let (roots, surface) = (self.roots(peer).await, surface(peer));
                    blocking(&self.inner, move |i| i.inject(call, &roots, &surface)).await?
                }
                Err(why) => Err(why),
            },
            "mcli_admin_config_explain" if self.inner.admin => match parse::<Nothing>(arguments) {
                Ok(_) => {
                    let root = self.here(peer).await;
                    blocking(&self.inner, move |i| {
                        admin::explain(&i.home, &i.start_agent, &root)
                    })
                    .await?
                }
                Err(why) => Err(why),
            },
            "mcli_admin_config_set" if self.inner.admin => match parse::<Set>(arguments) {
                Ok(call) => {
                    let root = self.here(peer).await;
                    blocking(&self.inner, move |i| {
                        admin::set(&i.home, &i.start_agent, &root, &call.key, call.value)
                    })
                    .await?
                }
                Err(why) => Err(why),
            },
            _ => return Err(unknown()),
        };
        Ok(match answer {
            Ok(value) => CallToolResult::structured(value),
            Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
        })
    }

    /// Tells the client when the rules, the packs or an upstream change.
    async fn watch(self, peer: Peer<RoleServer>, mut known: String) {
        let mut upstream = self.inner.upstream.changes();
        loop {
            tokio::select! {
                () = tokio::time::sleep(self.inner.watch_every) => {
                    // A different list is announced through `upstream`. Only a
                    // request starts a daemon, never this loop.
                    if self.refresh(false).await.is_err() {
                        continue;
                    }
                    let Ok(now) = blocking(&self.inner, Inner::fingerprint).await else {
                        continue;
                    };
                    if now == known {
                        continue;
                    }
                    known = now;
                }
                changed = upstream.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
            if peer.notify_tool_list_changed().await.is_err() {
                break;
            }
        }
    }
}

fn unknown() -> ErrorData {
    ErrorData::invalid_params("there is no such tool", None)
}

impl ServerHandler for McliServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .build();
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("mcli", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Scaffold from the organisation's pinned patterns with list_patterns and \
                 inject_pattern. explain_finding says why mcli flagged something.",
            )
    }

    /// Only revisions with a handshake: later ones announce changes differently.
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        ProtocolVersion::KNOWN_VERSIONS
            .iter()
            .filter(|v| v.has_initialize())
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        // What is approved at the start is not a change.
        let _ = self.refresh(false).await;
        let known = blocking(&self.inner, Inner::fingerprint)
            .await
            .unwrap_or_default();
        tokio::spawn(self.clone().watch(context.peer, known));
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let unapproved = self.refresh(true).await?;
        let proxied = self.inner.upstream.list_tools().await;
        let mut degraded = self.flush(&context.peer).await?;
        degraded.extend(unapproved.map(String::from));
        let mut tools = local_tools();
        tools.extend(proxied.tools);
        if self.inner.admin {
            tools.extend(admin_tools());
        }
        let withheld: Vec<String> = proxied
            .withheld
            .iter()
            .map(|w| format!("{}__{}", w.server.replace(['/', '.'], "-"), w.tool))
            .collect();
        let unavailable: Vec<&str> = proxied.unavailable.iter().map(|e| e.server()).collect();
        let mut result = ListToolsResult::with_all_items(tools);
        result.meta = meta(vec![
            ("mcli/withheld", json!(withheld)),
            ("mcli/unavailable", json!(unavailable)),
            ("mcli/degraded", json!(degraded)),
        ]);
        Ok(result)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Upstream ids cannot contain `__`, and no local name does.
        let result = match request.name.contains("__") {
            true => self.proxy(request, &context.peer).await?,
            false => self.local(request, &context.peer).await?,
        };
        Ok(result.into())
    }
}

/// Serves one session on `transport`, until the client closes it.
pub async fn serve<T, E, A>(server: McliServer, transport: T) -> Result<(), ServeError>
where
    T: IntoTransport<RoleServer, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let running = server
        .serve(transport)
        .await
        .map_err(|_| ServeError::Start)?;
    running.waiting().await.map_err(|_| ServeError::Start)?;
    Ok(())
}

/// Serves on stdin and stdout, which carry nothing but the protocol.
pub fn run_stdio(config: Config) -> Result<(), ServeError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let served = runtime.block_on(async {
        let server = McliServer::new(config)?;
        serve(server, rmcp::transport::io::stdio()).await
    });
    // A read of stdin cannot be cancelled, so do not wait for it.
    runtime.shutdown_background();
    served
}
