//! HTTP/1.1 over the Unix socket.
//!
//! Everything a client controls is bounded: connections, buffered body bytes,
//! the time to send headers and body, a connection's life and the shutdown drain.
//! Body bytes are charged as they arrive and nobody queues for them; when the
//! connections run out, the longest idle one makes room.

use std::collections::BTreeMap;
use std::future::{poll_fn, Future};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::{Body, HttpBody};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use mcli_contracts::{
    ErrorBody, ErrorDetail, HealthReport, HealthStatus, HookEvalRequest, HookEvalResponse, Kind,
    Trigger,
};
use mcli_core::{ErrorCode, McliError, McliHome};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_telemetry::EventSink;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::timeout;

use crate::auth::{self, PeerCredentials};
use crate::settings::{Change, Settings};
use crate::{client, lineage, paths, patterns, record};

/// Set by a git hook run with `MCLI_BYPASS_REASON`. The reason stays on this machine.
pub const BYPASS_HEADER: &str = "x-mcli-bypass";
/// A configuration value.
const MAX_SETTING: usize = 4 * 1024;
pub const MAX_BODY: usize = mcli_contracts::MAX_DOCUMENT_BYTES;

const MAX_CONNECTIONS: usize = 256;
/// Request bytes held at once, across connections.
const BODY_BUDGET: usize = 64 * 1024 * 1024;
/// Held back for bodies no larger than `SMALL_BODY`, so large ones cannot keep
/// ordinary hooks out.
const SMALL_RESERVE: usize = 16 * 1024 * 1024;
/// Room for a 200 KiB file (G2) with its JSON escaping.
const SMALL_BODY: usize = 512 * 1024;
/// A full server drops a connection that has been quiet this long.
const EVICT_AFTER: Duration = Duration::from_millis(250);
/// Health reports computed at once; they share the blocking pool with hooks.
const PLUMBING_WORKERS: usize = 2;
const PLUMBING_WAIT: Duration = Duration::from_secs(1);
/// Also how long an idle keep-alive connection lasts.
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const BODY_TIMEOUT: Duration = Duration::from_secs(5);
/// Ends clients that never read their responses.
const CONNECTION_LIFETIME: Duration = Duration::from_secs(60);
/// After shutdown: time to finish, then time to deliver the 503s.
const DRAIN_GRACE: Duration = Duration::from_secs(2);
const DRAIN_FLUSH: Duration = Duration::from_millis(500);

pub struct ServerConfig {
    pub peers: Arc<dyn PeerCredentials>,
    /// The only user id served.
    pub uid: u32,
    pub host: Arc<EvaluatorHost>,
    pub max_body: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Running,
    Draining,
    /// The grace period is over; unfinished requests get 503.
    Expired,
}

/// Also returns once the server is gone.
async fn reached(phase: &mut watch::Receiver<Phase>, target: Phase) {
    // The borrowed value is dropped here; it may not live across an await.
    let _ = phase.wait_for(|p| *p >= target).await;
}

#[derive(Default)]
struct Counters {
    requests: AtomicU64,
    refused_peers: AtomicU64,
    rejected_requests: AtomicU64,
    unavailable: AtomicU64,
    overloaded: AtomicU64,
    evicted: AtomicU64,
    /// Patterns written, by this daemon or reported to it.
    injections: AtomicU64,
    /// Proxied MCP calls and withheld tools reported by `mcli mcp serve`.
    tool_invocations: AtomicU64,
    tools_withheld: AtomicU64,
}

struct App {
    host: Arc<EvaluatorHost>,
    settings: Arc<Settings>,
    sink: Option<Arc<dyn EventSink>>,
    home: Option<McliHome>,
    max_body: usize,
    /// One permit per KiB of request body.
    budget: Arc<Semaphore>,
    reserve: Arc<Semaphore>,
    plumbing: Arc<Semaphore>,
    deadline: Duration,
    phase: watch::Receiver<Phase>,
    since: String,
    counters: Counters,
}

/// Whether a connection is being worked for, and when it last did anything.
struct Activity(Mutex<(usize, Instant)>);

impl Activity {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((0, Instant::now()))))
    }

    fn lock(&self) -> MutexGuard<'_, (usize, Instant)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn touch(&self) {
        self.lock().1 = Instant::now();
    }

    /// Since when nothing has happened; `None` while a request is being answered.
    fn idle_since(&self) -> Option<Instant> {
        let state = self.lock();
        (state.0 == 0).then_some(state.1)
    }

    /// Not to be evicted while the guard lives.
    fn busy(self: &Arc<Self>) -> Busy {
        self.lock().0 += 1;
        Busy(self.clone())
    }
}

struct Busy(Arc<Activity>);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.0 -= 1;
        state.1 = Instant::now();
    }
}

struct Open {
    task: AbortHandle,
    activity: Arc<Activity>,
}

/// A connection slot, taken from the longest idle connection if there is none.
async fn free_slot(
    slots: &Arc<Semaphore>,
    open: &mut Vec<Open>,
    evicted: &AtomicU64,
) -> Option<OwnedSemaphorePermit> {
    loop {
        if let Ok(slot) = slots.clone().try_acquire_owned() {
            return Some(slot);
        }
        open.retain(|c| !c.task.is_finished());
        let oldest = open
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((c.activity.idle_since()?, i)))
            .min();
        let wait = match oldest {
            Some((since, i)) if since.elapsed() >= EVICT_AFTER => {
                open.swap_remove(i).task.abort();
                evicted.fetch_add(1, Ordering::Relaxed);
                return slots.clone().acquire_owned().await.ok();
            }
            Some((since, _)) => EVICT_AFTER.saturating_sub(since.elapsed()),
            None => EVICT_AFTER,
        };
        if let Ok(slot) = timeout(wait, slots.clone().acquire_owned()).await {
            return slot.ok();
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Peer {
    allowed: bool,
    /// Still unaccepted when shutdown began.
    late: bool,
}

/// Serve until `shutdown` resolves, then finish or refuse what is in flight.
pub async fn serve(
    listener: UnixListener,
    config: ServerConfig,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), McliError> {
    let deadline = HostLimits::default().deadline;
    serve_with_deadline(listener, config, deadline, shutdown).await
}

/// As `serve`, with `deadline` for each evaluation, counted from the moment the
/// request has been received in full.
pub async fn serve_with_deadline(
    listener: UnixListener,
    config: ServerConfig,
    deadline: Duration,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), McliError> {
    serve_observed(listener, config, deadline, None, shutdown).await
}

/// As `serve_with_deadline`, recording every evaluation in `sink`.
pub async fn serve_observed(
    listener: UnixListener,
    config: ServerConfig,
    deadline: Duration,
    sink: Option<Arc<dyn EventSink>>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), McliError> {
    serve_daemon(listener, config, deadline, sink, None, None, shutdown).await
}

/// As `serve_observed`, answering lineage questions from the store in `home`.
pub async fn serve_daemon(
    listener: UnixListener,
    config: ServerConfig,
    deadline: Duration,
    sink: Option<Arc<dyn EventSink>>,
    settings: Option<Arc<Settings>>,
    home: Option<McliHome>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), McliError> {
    // Compile the schema now, not inside the first hook's latency budget.
    tokio::task::spawn_blocking(|| drop(mcli_contracts::parse(Kind::HookRequest, b"{}")))
        .await
        .map_err(|e| McliError::new(ErrorCode::Io, format!("server start: {e}")))?;

    let (phase, watched) = watch::channel(Phase::Running);
    let settings =
        settings.unwrap_or_else(|| Arc::new(Settings::new(Arc::clone(&config.host), None)));
    let app = Arc::new(App {
        settings,
        host: config.host,
        sink,
        home,
        max_body: config.max_body,
        budget: Arc::new(Semaphore::new(
            kib(BODY_BUDGET.max(config.max_body)) as usize
        )),
        reserve: Arc::new(Semaphore::new(kib(SMALL_RESERVE) as usize)),
        plumbing: Arc::new(Semaphore::new(PLUMBING_WORKERS)),
        deadline,
        phase: watched.clone(),
        since: rfc3339(SystemTime::now()),
        counters: Counters::default(),
    });
    let router = router(app.clone());

    let peers = config.peers;
    let uid = config.uid;
    let connect = |stream: UnixStream, late: bool| {
        let peer = Peer {
            allowed: auth::allowed(peers.uid(&stream), uid),
            late,
        };
        let activity = Activity::new();
        let router = router
            .clone()
            .layer(Extension(peer))
            .layer(Extension(activity.clone()));
        (connection(stream, router, late, watched.clone()), activity)
    };

    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    let mut open = Vec::new();
    tokio::pin!(shutdown);
    loop {
        while connections.try_join_next().is_some() {}
        open.retain(|c: &Open| !c.task.is_finished());
        let accepted = tokio::select! {
            () = &mut shutdown => break,
            accepted = listener.accept() => accepted,
        };
        let stream = match accepted {
            Ok((stream, _)) => stream,
            Err(e) => {
                // Usually out of descriptors; do not spin on it.
                tracing::warn!(error = %e, "accept failed");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let slot = tokio::select! {
            () = &mut shutdown => {
                connections.spawn(connect(stream, true).0);
                break;
            }
            slot = free_slot(&slots, &mut open, &app.counters.evicted) => slot,
        };
        let (served, activity) = connect(stream, false);
        let task = connections.spawn(async move {
            served.await;
            drop(slot);
        });
        open.push(Open { task, activity });
    }

    phase.send_replace(Phase::Draining);
    // Clients already queued get an answer instead of a reset.
    match listener.into_std() {
        Ok(queued) => {
            for _ in 0..MAX_CONNECTIONS {
                let Ok((stream, _)) = queued.accept() else {
                    break;
                };
                let stream = stream
                    .set_nonblocking(true)
                    .and_then(|()| UnixStream::from_std(stream));
                if let Ok(stream) = stream {
                    connections.spawn(connect(stream, true).0);
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not drain the accept queue"),
    }

    if timeout(DRAIN_GRACE, join_all(&mut connections))
        .await
        .is_err()
    {
        phase.send_replace(Phase::Expired);
        if timeout(DRAIN_FLUSH, join_all(&mut connections))
            .await
            .is_err()
        {
            tracing::warn!(open = connections.len(), "closing stalled connections");
            connections.shutdown().await;
        }
    }
    Ok(())
}

async fn join_all(tasks: &mut JoinSet<()>) {
    while tasks.join_next().await.is_some() {}
}

async fn connection(
    stream: UnixStream,
    router: Router,
    late: bool,
    mut phase: watch::Receiver<Phase>,
) {
    let served = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router));
    let run = async {
        tokio::pin!(served);
        tokio::select! {
            done = served.as_mut() => done,
            // A late connection closes itself with its 503.
            () = reached(&mut phase, Phase::Draining), if !late => {
                served.as_mut().graceful_shutdown();
                served.await
            }
        }
    };
    match timeout(CONNECTION_LIFETIME, run).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::debug!(error = %e, "connection ended"),
        Err(_) => tracing::debug!("connection outlived its limit"),
    }
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/v1/hooks/evaluate", post(evaluate))
        .route("/v1/system/plumbing", get(plumbing))
        .route("/v1/commits", post(commit))
        .route("/v1/patterns/inject", post(inject))
        .route("/v1/patterns/injected", post(injected))
        .route("/v1/mcp/events", post(proxied))
        .route("/v1/lineage/{*reference}", get(lineage_of))
        .route("/v1/config", get(config))
        .route("/v1/rules", get(rule))
        .route("/v1/org/mcp", get(org_mcp))
        .route(
            "/v1/config/local/{*key}",
            put(set_config).delete(unset_config),
        )
        .fallback(|| async { error(StatusCode::NOT_FOUND, "not_found", "no such endpoint") })
        .method_not_allowed_fallback(|| async {
            error(
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "method not allowed",
            )
        })
        .layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app)
}

fn error(status: StatusCode, code: &str, message: &str) -> Response {
    let body = ErrorBody {
        error: ErrorDetail {
            code: code.into(),
            message: message.into(),
            hint: None,
        },
    };
    (status, Json(body)).into_response()
}

fn closing(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

fn stopping(app: &App) -> Response {
    app.counters.unavailable.fetch_add(1, Ordering::Relaxed);
    closing(error(
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
        "the daemon is stopping",
    ))
}

/// The peer check, ahead of every route, and the end of the drain.
async fn gate(
    State(app): State<Arc<App>>,
    Extension(peer): Extension<Peer>,
    request: Request,
    next: Next,
) -> Response {
    app.counters.requests.fetch_add(1, Ordering::Relaxed);
    if !peer.allowed {
        app.counters.refused_peers.fetch_add(1, Ordering::Relaxed);
        return closing(error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only the daemon's own user may call it",
        ));
    }
    if peer.late {
        return stopping(&app);
    }
    let mut phase = app.phase.clone();
    let response = tokio::select! {
        biased;
        response = next.run(request) => response,
        () = reached(&mut phase, Phase::Expired) => return stopping(&app),
    };
    if response.status().is_client_error() {
        app.counters
            .rejected_requests
            .fetch_add(1, Ordering::Relaxed);
    }
    response
}

/// Bytes as budget permits.
fn kib(bytes: usize) -> u32 {
    u32::try_from(bytes / 1024 + 1).unwrap_or(u32::MAX)
}

fn too_large() -> Response {
    closing(error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        "the request body is over the size limit",
    ))
}

fn internal() -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "the daemon failed to handle the request",
    )
}

fn overloaded(app: &App, message: &str) -> Response {
    app.counters.overloaded.fetch_add(1, Ordering::Relaxed);
    closing(error(
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
        message,
    ))
}

/// The budget held by one request body.
#[derive(Default)]
struct Charge {
    kib: u32,
    permits: Vec<OwnedSemaphorePermit>,
}

impl Charge {
    /// Cover a body that has reached `len` bytes, without waiting.
    fn grow(&mut self, app: &App, len: usize) -> bool {
        let more = kib(len).saturating_sub(self.kib);
        if more == 0 {
            return true;
        }
        let permit = app
            .budget
            .clone()
            .try_acquire_many_owned(more)
            .or_else(|e| {
                if len > SMALL_BODY {
                    return Err(e);
                }
                app.reserve.clone().try_acquire_many_owned(more)
            });
        let Ok(permit) = permit else {
            return false;
        };
        self.kib += more;
        self.permits.push(permit);
        true
    }
}

/// The whole body, charged as it arrives rather than as it is declared.
async fn receive(
    app: &App,
    mut body: Body,
    activity: &Activity,
) -> Result<(Vec<u8>, Charge), Response> {
    let mut bytes = Vec::new();
    let mut charge = Charge::default();
    while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        let Ok(frame) = frame else {
            return Err(closing(error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "the request body could not be read",
            )));
        };
        let Ok(data) = frame.into_data() else {
            continue; // trailers
        };
        let len = bytes.len() + data.len();
        if len > app.max_body {
            return Err(too_large());
        }
        if !charge.grow(app, len) {
            return Err(overloaded(app, "too many request bytes are in flight"));
        }
        bytes.extend_from_slice(&data);
        activity.touch();
    }
    Ok((bytes, charge))
}

/// A whole request body, within the size, budget and time limits.
async fn body_of(
    app: &App,
    activity: &Activity,
    request: Request<Body>,
) -> Result<(Vec<u8>, Charge), Response> {
    let received = receive(app, request.into_body(), activity);
    match timeout(BODY_TIMEOUT, received).await {
        Ok(received) => received,
        Err(_) => Err(closing(error(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "the request body took too long",
        ))),
    }
}

/// Returns what is being lost, which is never silent (G6).
fn record_all(sink: &dyn EventSink, events: Vec<mcli_telemetry::RawEvent>) -> Vec<&'static str> {
    for event in events {
        sink.emit(event);
    }
    [
        (sink.lineage_losing(), "lineage"),
        (sink.losing(), "telemetry"),
    ]
    .into_iter()
    .filter_map(|(losing, name)| losing.then_some(name))
    .collect()
}

fn recorded(app: &App, events: impl FnOnce() -> Vec<mcli_telemetry::RawEvent>) -> Response {
    let Some(sink) = &app.sink else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "nothing is being recorded",
        );
    };
    let degraded = record_all(sink.as_ref(), events());
    Json(serde_json::json!({ "degraded": degraded })).into_response()
}

/// A commit reported by the `post-commit` shim. It is only queued here.
async fn commit(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    request: Request<Body>,
) -> Response {
    let (body, _charge) = match body_of(&app, &activity, request).await {
        Ok(received) => received,
        Err(refusal) => return refusal,
    };
    let _busy = activity.busy();
    let Some(record) = lineage::CommitRecord::parse(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "not a commit record",
        );
    };
    recorded(&app, || record::committed(&record, &app.host.snapshot()))
}

/// An injection the command line made itself. It is only queued here.
async fn injected(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    request: Request<Body>,
) -> Response {
    let (body, _charge) = match body_of(&app, &activity, request).await {
        Ok(received) => received,
        Err(refusal) => return refusal,
    };
    let _busy = activity.busy();
    let Some(record) = lineage::InjectionRecord::parse(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "not an injection record",
        );
    };
    app.counters.injections.fetch_add(1, Ordering::Relaxed);
    recorded(&app, || record::injected(&record, &app.host.snapshot()))
}

/// A proxied MCP tool, reported by `mcli mcp serve`. It is only queued here.
async fn proxied(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    request: Request<Body>,
) -> Response {
    let (body, _charge) = match body_of(&app, &activity, request).await {
        Ok(received) => received,
        Err(refusal) => return refusal,
    };
    let _busy = activity.busy();
    let Some(record) = lineage::McpRecord::parse(&body) else {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "not an MCP tool record",
        );
    };
    match record.event {
        lineage::McpEvent::Invoked => &app.counters.tool_invocations,
        lineage::McpEvent::Withheld => &app.counters.tools_withheld,
    }
    .fetch_add(1, Ordering::Relaxed);
    recorded(&app, || {
        vec![record::proxied(&record, &app.host.snapshot())]
    })
}

/// Plan, and unless it is a dry run write, a pattern.
async fn inject(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    request: Request<Body>,
) -> Response {
    let Some(home) = app.home.clone() else {
        return error(StatusCode::NOT_FOUND, "not_found", "no such endpoint");
    };
    let (body, charge) = match body_of(&app, &activity, request).await {
        Ok(received) => received,
        Err(refusal) => return refusal,
    };
    let _busy = activity.busy();
    let turn = timeout(PLUMBING_WAIT, app.plumbing.clone().acquire_owned()).await;
    let Ok(Ok(turn)) = turn else {
        return overloaded(&app, "too many injections are running");
    };
    let (host, sink, app) = (app.host.clone(), app.sink.clone(), app.clone());
    let settings = app.settings.clone();
    // Verifying packs and writing files block; a write once begun is finished.
    tokio::task::spawn_blocking(move || {
        let (_turn, _charge) = (turn, charge);
        // Each file is judged as a request to evaluate it would be.
        let evaluate = |request: &HookEvalRequest| {
            let deadline = Instant::now() + app.deadline;
            judged(&settings, sink.as_deref(), request.clone(), false, deadline)
                .ok_or_else(|| client::Failure::Refused("a path is outside the workspace".into()))
        };
        let (mut answer, record) = match patterns::inject(&home, &body, evaluate) {
            Ok(done) => done,
            Err(refused) => return error(refused.status, refused.code, &refused.message),
        };
        if record.is_some() {
            app.counters.injections.fetch_add(1, Ordering::Relaxed);
        }
        if let (Some(record), Some(sink)) = (record, sink) {
            let lost = record_all(sink.as_ref(), record::injected(&record, &host.snapshot()));
            if let Some(degraded) = answer["degraded"].as_array_mut() {
                for what in lost {
                    if !degraded.iter().any(|d| d == what) {
                        degraded.push(what.into());
                    }
                }
            }
        }
        Json(answer).into_response()
    })
    .await
    .unwrap_or_else(|e| {
        tracing::error!(error = %e, "injection worker failed");
        internal()
    })
}

async fn lineage_of(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    UrlPath(reference): UrlPath<String>,
) -> Response {
    let Some(home) = app.home.clone() else {
        return error(StatusCode::NOT_FOUND, "not_found", "no such endpoint");
    };
    let _busy = activity.busy();
    let turn = timeout(PLUMBING_WAIT, app.plumbing.clone().acquire_owned()).await;
    let Ok(Ok(turn)) = turn else {
        return overloaded(&app, "too many queries are running");
    };
    let answered = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        lineage::lookup(&home, &reference)
    });
    match answered.await {
        Ok(Ok(Some(report))) => Json(report.export()).into_response(),
        Ok(Ok(None)) => error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the reference is not an entity id, commit id or blob id",
        ),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "lineage query failed");
            internal()
        }
        Err(_) => internal(),
    }
}

async fn evaluate(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    request: Request<Body>,
) -> Response {
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|len| len > app.max_body) {
        return too_large();
    }
    let bypass = request.headers().contains_key(BYPASS_HEADER);
    let received = receive(&app, request.into_body(), &activity);
    let (body, charge) = match timeout(BODY_TIMEOUT, received).await {
        Ok(Ok(received)) => received,
        Ok(Err(refusal)) => return refusal,
        Err(_) => {
            return closing(error(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "the request body took too long",
            ))
        }
    };
    // From here on, queueing, decoding and path checks count against it.
    let deadline = Instant::now() + app.deadline;
    let _busy = activity.busy();
    let (settings, sink) = (app.settings.clone(), app.sink.clone());
    // Decoding, path checks and evaluation all block.
    tokio::task::spawn_blocking(move || {
        let _charge = charge;
        decide(&settings, sink.as_deref(), &body, bypass, deadline)
    })
    .await
    .unwrap_or_else(|e| {
        tracing::error!(error = %e, "request worker failed");
        internal()
    })
}

fn decide(
    settings: &Settings,
    sink: Option<&dyn EventSink>,
    body: &[u8],
    bypass: bool,
    deadline: Instant,
) -> Response {
    let invalid = |message| error(StatusCode::BAD_REQUEST, "invalid_request", message);
    // The contract loader also reads YAML; this API is JSON only.
    if serde_json::from_slice::<serde::de::IgnoredAny>(body).is_err() {
        return invalid("the request body is not JSON");
    }
    let Ok(request) = mcli_contracts::decode::<HookEvalRequest>(Kind::HookRequest, body) else {
        return invalid("the request does not match the v1 schema");
    };
    match judged(settings, sink, request, bypass, deadline) {
        Some(response) => Json(response).into_response(),
        None => invalid("a path is outside the workspace root"),
    }
}

/// Evaluates and records a decoded request; `None` if a path of it leaves the
/// workspace.
fn judged(
    settings: &Settings,
    sink: Option<&dyn EventSink>,
    request: HookEvalRequest,
    bypass: bool,
    deadline: Instant,
) -> Option<HookEvalResponse> {
    let started = Instant::now();
    paths::confine(&request).ok()?;
    let (trigger, request_id) = (request.trigger, request.request_id.clone());
    let event = sink.map(|sink| (sink, record::seen(&request)));
    let host = settings.host();
    noted(settings, sink);
    let mut snapshot = host.snapshot();
    let mut degraded = Vec::new();
    if settings.error().is_some() {
        degraded.push("local-config");
    }
    if settings.org_degraded() {
        degraded.push("org-config");
    }
    match mcli_config::file::repo(Path::new(&request.workspace_root)) {
        Some(Ok(repo)) if !repo.doc.rules.is_empty() => {
            snapshot = Arc::new(mcli_config::merge(&snapshot, &[repo]).snapshot);
        }
        Some(Err(_)) => degraded.push("repo-config"),
        _ => {}
    }
    // For a person at a git hook; an assistant's own hooks cannot ask for it.
    let mut bypassed = None;
    if bypass && matches!(trigger, Trigger::PreCommit | Trigger::PrePush) {
        let (without, rules) = mcli_config::bypass(&snapshot);
        snapshot = Arc::new(without);
        if !rules.is_empty() {
            degraded.push("bypassed");
        }
        bypassed = Some(rules);
    }
    let mut response = host.evaluate_on(request, Arc::clone(&snapshot), deadline);
    response
        .degraded
        .extend(degraded.into_iter().map(String::from));
    // Ids only: no paths or content (G5).
    tracing::info!(
        target: "mcli_agent::requests",
        ?request_id,
        trigger = %serde_json::to_value(trigger).unwrap_or_default(),
        decision = ?response.decision,
        "evaluated"
    );
    if let Some((sink, event)) = event {
        if let Some(rules) = bypassed {
            let base = record::concluded(event.clone(), &response, &snapshot, started.elapsed());
            sink.emit(record::bypassed(&base, rules));
        }
        sink.emit(record::concluded(
            event,
            &response,
            &snapshot,
            started.elapsed(),
        ));
        // A lost record is never silent (G6).
        for (losing, name) in [
            (sink.losing(), "telemetry"),
            (sink.lineage_losing(), "lineage"),
        ] {
            if losing {
                response.degraded.push(name.into());
            }
        }
        response.degraded.sort();
        response.degraded.dedup();
    }
    Some(response)
}

/// Looks at the local file, and records a change however it was found.
fn noted(settings: &Settings, sink: Option<&dyn EventSink>) {
    settings.poll();
    if let (Some(change), Some(sink)) = (settings.take_change(), sink) {
        let applied = change == Change::Applied;
        sink.emit(record::configured(applied, &settings.host().snapshot()));
    }
    noted_org(settings, sink);
}

/// Records organisation changes. An event names the bundle by digest, sequence
/// and signer; never its content, nor why it was refused.
pub(crate) fn noted_org(settings: &Settings, sink: Option<&dyn EventSink>) {
    for change in settings.take_org_changes() {
        let Some(sink) = sink else { continue };
        let applied = change.change == Change::Applied;
        let mut event = record::configured(applied, &settings.host().snapshot());
        if let Some(bundle) = &change.bundle {
            event.config_revision.clone_from(&bundle.digest);
        }
        event.bundle = change.bundle;
        sink.emit(event);
    }
}

/// The approved upstream servers, for `mcli mcp serve`.
async fn org_mcp(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
) -> Response {
    let _busy = activity.busy();
    let (settings, sink) = (app.settings.clone(), app.sink.clone());
    tokio::task::spawn_blocking(move || {
        noted(&settings, sink.as_deref());
        Json(settings.org_mcp(SystemTime::now())).into_response()
    })
    .await
    .unwrap_or_else(|_| internal())
}

#[derive(serde::Deserialize)]
struct ConfigQuery {
    workspace: Option<std::path::PathBuf>,
}

async fn config(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    Query(query): Query<ConfigQuery>,
) -> Response {
    let _busy = activity.busy();
    let (settings, sink) = (app.settings.clone(), app.sink.clone());
    tokio::task::spawn_blocking(move || {
        noted(&settings, sink.as_deref());
        let workspace = query.workspace.filter(|w| w.is_absolute());
        Json(settings.effective(workspace.as_deref())).into_response()
    })
    .await
    .unwrap_or_else(|_| internal())
}

#[derive(serde::Deserialize)]
struct RuleQuery {
    id: String,
    workspace: Option<std::path::PathBuf>,
}

async fn rule(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    Query(query): Query<RuleQuery>,
) -> Response {
    let _busy = activity.busy();
    let (settings, sink) = (app.settings.clone(), app.sink.clone());
    tokio::task::spawn_blocking(move || {
        noted(&settings, sink.as_deref());
        let workspace = query.workspace.filter(|w| w.is_absolute());
        let (explanation, degraded) = settings.explain(workspace.as_deref(), &query.id);
        Json(serde_json::json!({ "explanation": explanation, "degraded": degraded }))
            .into_response()
    })
    .await
    .unwrap_or_else(|_| internal())
}

async fn set_config(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    UrlPath(key): UrlPath<String>,
    request: Request<Body>,
) -> Response {
    let _busy = activity.busy();
    let read = axum::body::to_bytes(request.into_body(), MAX_SETTING);
    let Ok(Ok(body)) = timeout(BODY_TIMEOUT, read).await else {
        return too_large();
    };
    let value = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|mut v| v.get_mut("value").map(serde_json::Value::take));
    match value {
        Some(value) => edit(app, key, Some(value)).await,
        None => error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "expected {\"value\": ...}",
        ),
    }
}

async fn unset_config(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
    UrlPath(key): UrlPath<String>,
) -> Response {
    let _busy = activity.busy();
    edit(app, key, None).await
}

async fn edit(app: Arc<App>, key: String, value: Option<serde_json::Value>) -> Response {
    let (settings, sink) = (app.settings.clone(), app.sink.clone());
    tokio::task::spawn_blocking(move || {
        noted(&settings, sink.as_deref());
        match settings.edit(&key, value) {
            Ok(()) => {
                noted(&settings, sink.as_deref());
                Json(settings.effective(None)).into_response()
            }
            Err(why) => error(StatusCode::BAD_REQUEST, "invalid_request", &why),
        }
    })
    .await
    .unwrap_or_else(|_| internal())
}

async fn plumbing(
    State(app): State<Arc<App>>,
    Extension(activity): Extension<Arc<Activity>>,
) -> Response {
    let _busy = activity.busy();
    let turn = timeout(PLUMBING_WAIT, app.plumbing.clone().acquire_owned()).await;
    let Ok(Ok(turn)) = turn else {
        return overloaded(&app, "too many health checks are running");
    };
    let (host, sink) = (app.host.clone(), app.sink.clone());
    let computed = tokio::task::spawn_blocking(move || {
        // Held by the worker, so a caller that gives up does not free it early.
        let _turn = turn;
        let mut components = host.health();
        components.extend(sink.iter().flat_map(|s| s.reports()));
        components
    });
    let Ok(mut components) = computed.await else {
        return internal();
    };
    components.push(own_health(&app));
    Json(serde_json::json!({ "components": components })).into_response()
}

fn own_health(app: &App) -> HealthReport {
    let c = &app.counters;
    let counters: BTreeMap<String, u64> = [
        ("requests", &c.requests),
        ("refused_peers", &c.refused_peers),
        ("rejected_requests", &c.rejected_requests),
        ("unavailable", &c.unavailable),
        ("overloaded", &c.overloaded),
        ("evicted", &c.evicted),
        ("injections", &c.injections),
        ("tool_invocations", &c.tool_invocations),
        ("tools_withheld", &c.tools_withheld),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_string(), value.load(Ordering::Relaxed)))
    .collect();
    HealthReport {
        component_id: "mcli-agent".into(),
        interface_id: Some("IF-06".into()),
        status: HealthStatus::Healthy,
        reason: None,
        since: app.since.clone(),
        counters,
        detail: Default::default(),
    }
}

/// UTC to the second; the days-to-date step is Howard Hinnant's `civil_from_days`.
pub(crate) fn rfc3339(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_rfc3339() {
        let at = |secs| rfc3339(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(at(1_798_761_599), "2026-12-31T23:59:59Z");
    }
}
