//! Plan 03: the hook API over a real Unix socket.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mcli_agent::auth::{PeerCredentials, SystemPeer};
use mcli_agent::daemon::raise_fd_limit;
use mcli_agent::lifecycle::Instance;
use mcli_agent::server::{serve_with_deadline, ServerConfig, MAX_BODY};
use mcli_contracts::{HealthReport, HealthStatus, HookEvalRequest, Kind};
use mcli_core::{Env, McliHome};
use mcli_domain::host::{EvalContext, EvalError, Evaluator, EvaluatorHost, HostLimits};
use mcli_domain::policy::Finding;
use serde_json::{json, Value};
use tokio::sync::oneshot;

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

/// Socket paths are limited to about 100 bytes.
fn short_tempdir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    if dir.path().as_os_str().len() < 60 {
        return dir;
    }
    tempfile::tempdir_in("/tmp").unwrap()
}

/// Sleeps, after saying that it started.
struct Slow {
    time: Duration,
    started: Mutex<mpsc::Sender<()>>,
}

impl Evaluator for Slow {
    fn id(&self) -> &str {
        "slow"
    }
    fn evaluate(&self, _: &HookEvalRequest, _: &EvalContext) -> Result<Vec<Finding>, EvalError> {
        let _ = self.started.lock().unwrap().send(());
        thread::sleep(self.time);
        Ok(Vec::new())
    }
    fn health(&self) -> HealthReport {
        HealthReport {
            component_id: "slow".into(),
            interface_id: None,
            status: HealthStatus::Healthy,
            reason: None,
            since: "2026-01-01T00:00:00Z".into(),
            counters: BTreeMap::new(),
            detail: Default::default(),
        }
    }
}

/// BSD kernels refuse a connection when the accept queue is full (macOS: 128);
/// Linux makes the caller wait.
fn connect_queued(socket: &Path) -> UnixStream {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match UnixStream::connect(socket) {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused && Instant::now() < until => {
                thread::sleep(Duration::from_millis(5));
            }
            stream => return stream.unwrap(),
        }
    }
}

struct Daemon {
    dir: tempfile::TempDir,
    socket: PathBuf,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

struct Options {
    evaluators: Vec<Arc<dyn Evaluator>>,
    max_body: usize,
    uid: u32,
    deadline: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            evaluators: Vec::new(),
            max_body: MAX_BODY,
            uid: rustix::process::geteuid().as_raw(),
            deadline: Duration::from_secs(20),
        }
    }
}

impl Daemon {
    fn start(options: Options) -> Self {
        // Clients and server share this process.
        raise_fd_limit();
        let dir = short_tempdir();
        let home = McliHome::resolve(&OneVar(dir.path().join("h"))).unwrap();
        let socket = home.socket();
        let (stop, stopped) = oneshot::channel::<()>();
        let (ready, is_ready) = mpsc::channel();
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let instance = Instance::acquire(&home).unwrap().unwrap();
                let listener = instance.listen().unwrap();
                ready.send(()).unwrap();
                let peers: Arc<dyn PeerCredentials> = Arc::new(SystemPeer);
                let limits = HostLimits::default();
                let config = ServerConfig {
                    peers,
                    uid: options.uid,
                    host: Arc::new(EvaluatorHost::new(
                        options.evaluators,
                        Arc::default(),
                        limits,
                    )),
                    max_body: options.max_body,
                };
                serve_with_deadline(listener, config, options.deadline, async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
            });
        });
        is_ready.recv().unwrap();
        Self {
            dir,
            socket,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    fn connect(&self) -> UnixStream {
        let stream = connect_queued(&self.socket);
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        stream
    }

    fn shutdown(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }

    /// The golden request, with a workspace that exists.
    fn golden(&self) -> Value {
        let mut request: Value =
            serde_json::from_str(include_str!("../../contracts/fixtures/golden/request.json"))
                .unwrap();
        let root = self.dir.path().join("shop");
        std::fs::create_dir_all(root.join("src")).unwrap();
        request["workspace_root"] = json!(root);
        request
    }

    fn post(&self, body: &[u8]) -> (u16, Value) {
        let mut stream = self.connect();
        // A refusal may close the socket before the body is all written.
        let _ = stream.write_all(&head(body.len()));
        let _ = stream.write_all(body);
        response(stream)
    }

    fn get(&self, path: &str) -> (u16, Value) {
        let mut stream = self.connect();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        response(stream)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.shutdown();
        }
    }
}

fn head(length: usize) -> Vec<u8> {
    format!(
        "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {length}\r\n\r\n"
    )
    .into_bytes()
}

/// Status and JSON body; status 0 when the server closed without answering.
fn response(mut stream: UnixStream) -> (u16, Value) {
    let mut bytes = Vec::new();
    let _ = stream.read_to_end(&mut bytes);
    let text = String::from_utf8(bytes).unwrap();
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return (0, Value::Null);
    };
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn assert_error(reply: &(u16, Value), status: u16) {
    assert_eq!(reply.0, status, "{}", reply.1);
    mcli_contracts::parse(Kind::Error, reply.1.to_string().as_bytes()).unwrap();
    assert!(
        !reply.1.to_string().contains("SECRET"),
        "echoed: {}",
        reply.1
    );
}

fn slow(time: Duration) -> (Options, mpsc::Receiver<()>) {
    let (started, on_start) = mpsc::channel();
    let evaluator: Arc<dyn Evaluator> = Arc::new(Slow {
        time,
        started: Mutex::new(started),
    });
    let options = Options {
        evaluators: vec![evaluator],
        ..Options::default()
    };
    (options, on_start)
}

// 03-TC-01
#[test]
fn golden_request_is_allowed() {
    let daemon = Daemon::start(Options::default());
    let (status, body) = daemon.post(daemon.golden().to_string().as_bytes());
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["decision"], "allow");
    assert_eq!(body["request_id"], "golden-1");
    mcli_contracts::parse(Kind::HookResponse, body.to_string().as_bytes()).unwrap();
}

// 03-TC-02
#[test]
fn bad_requests_are_refused_and_the_daemon_stays_up() {
    let daemon = Daemon::start(Options::default());
    let golden = daemon.golden();
    let with = |key: &str, value: Value| {
        let mut request = golden.clone();
        request[key] = value;
        request.to_string()
    };
    for body in [
        "{\"SECRET\":".to_string(),
        "api_version: SECRET".to_string(),
        with("api_version", json!("SECRET")),
        with("workspace_root", json!("SECRET/relative")),
        with("SECRET", json!(1)),
    ] {
        assert_error(&daemon.post(body.as_bytes()), 400);
    }
    assert_error(&daemon.post(&vec![b'x'; MAX_BODY + 1]), 413);
    assert_eq!(daemon.post(golden.to_string().as_bytes()).0, 200);
}

// 03-TC-02: no Content-Length to go by.
#[test]
fn a_chunked_body_over_the_limit_is_refused() {
    let daemon = Daemon::start(Options {
        max_body: 1024,
        ..Options::default()
    });
    let mut stream = daemon.connect();
    let chunk = "x".repeat(4096);
    let _ = write!(
        stream,
        "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
         1000\r\n{chunk}\r\n0\r\n\r\n"
    );
    assert_error(&response(stream), 413);
    assert_eq!(daemon.get("/v1/system/plumbing").0, 200);
}

#[test]
fn unknown_routes_answer_with_the_error_body() {
    let daemon = Daemon::start(Options::default());
    assert_error(&daemon.get("/SECRET"), 404);
    assert_error(&daemon.get("/v1/hooks/evaluate"), 405);
}

#[test]
fn another_user_is_refused_on_every_route() {
    let daemon = Daemon::start(Options {
        uid: rustix::process::geteuid().as_raw().wrapping_add(1),
        ..Options::default()
    });
    assert_error(&daemon.post(daemon.golden().to_string().as_bytes()), 403);
    assert_error(&daemon.get("/v1/system/plumbing"), 403);
    assert_error(&daemon.get("/nowhere"), 403);
}

#[test]
fn slow_clients_are_timed_out() {
    let daemon = Daemon::start(Options::default());
    let mut headers = daemon.connect();
    headers.write_all(b"POST /v1/hooks/evaluate HT").unwrap();
    let mut body = daemon.connect();
    body.write_all(&head(100)).unwrap();
    body.write_all(b"{").unwrap();

    let start = Instant::now();
    assert!(matches!(response(headers).0, 0 | 408));
    assert_error(&response(body), 408);
    assert!(start.elapsed() < Duration::from_secs(15));
}

// 03-TC-09
#[test]
fn stop_lets_a_running_request_finish_and_removes_the_socket() {
    let (options, on_start) = slow(Duration::from_millis(500));
    let mut daemon = Daemon::start(options);
    let mut stream = daemon.connect();
    let body = daemon.golden().to_string();
    stream.write_all(&head(body.len())).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    on_start.recv_timeout(Duration::from_secs(10)).unwrap();

    daemon.shutdown();
    let (status, reply) = response(stream);
    assert_eq!(status, 200, "{reply}");
    assert!(!daemon.socket.exists());
}

// 03-TC-09
#[test]
fn a_request_that_outlasts_the_drain_gets_503() {
    let (options, on_start) = slow(Duration::from_secs(5));
    let mut daemon = Daemon::start(options);
    let mut stream = daemon.connect();
    let body = daemon.golden().to_string();
    stream.write_all(&head(body.len())).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    on_start.recv_timeout(Duration::from_secs(10)).unwrap();

    let reader = thread::spawn(move || response(stream));
    daemon.shutdown();
    assert_error(&reader.join().unwrap(), 503);
    assert!(!daemon.socket.exists());
}

// 03-TC-09
#[test]
fn idle_and_stalled_clients_cannot_delay_stop() {
    let mut daemon = Daemon::start(Options::default());
    let idle = daemon.connect();
    let mut headers = daemon.connect();
    headers.write_all(b"POST /v1/ho").unwrap();
    let mut body = daemon.connect();
    body.write_all(&head(100)).unwrap();
    // Make sure all three were accepted.
    assert_eq!(daemon.get("/v1/system/plumbing").0, 200);

    let start = Instant::now();
    daemon.shutdown();
    assert!(start.elapsed() < Duration::from_secs(4));
    assert_error(&response(body), 503);
    drop((idle, headers));
}

// 03-TC-10
#[test]
fn plumbing_reports_every_component_as_if_09() {
    let (options, _on_start) = slow(Duration::ZERO);
    let daemon = Daemon::start(options);
    let (status, body) = daemon.get("/v1/system/plumbing");
    assert_eq!(status, 200, "{body}");
    let components = body["components"].as_array().unwrap();
    for component in components {
        mcli_contracts::parse(Kind::Health, component.to_string().as_bytes()).unwrap();
    }
    let ids: Vec<&str> = components
        .iter()
        .map(|c| c["component_id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"mcli-agent") && ids.contains(&"slow"),
        "{ids:?}"
    );
}

/// Long enough for a loaded machine, far below the header and body timeouts.
const PROMPT: Duration = Duration::from_secs(2);

fn assert_served_promptly(daemon: &Daemon) {
    let body = daemon.golden().to_string();
    let start = Instant::now();
    let (status, reply) = daemon.post(body.as_bytes());
    assert_eq!(status, 200, "{reply}");
    assert!(start.elapsed() < PROMPT, "took {:?}", start.elapsed());
}

#[test]
fn declared_but_unsent_bodies_do_not_delay_a_small_request() {
    let daemon = Daemon::start(Options::default());
    let idle: Vec<UnixStream> = (0..40)
        .map(|_| {
            let mut stream = daemon.connect();
            stream.write_all(&head(MAX_BODY)).unwrap();
            stream
        })
        .collect();
    thread::sleep(Duration::from_millis(200));
    assert_served_promptly(&daemon);
    drop(idle);
}

#[test]
fn stalled_large_bodies_leave_room_for_small_ones_and_refuse_large_ones_at_once() {
    let daemon = Daemon::start(Options::default());
    let part = vec![b' '; MAX_BODY - 1];
    let stalled: Vec<UnixStream> = (0..8)
        .map(|_| {
            let mut stream = daemon.connect();
            stream.write_all(&head(MAX_BODY)).unwrap();
            stream.write_all(&part).unwrap();
            stream
        })
        .collect();
    thread::sleep(Duration::from_millis(300));
    assert_served_promptly(&daemon);
    let start = Instant::now();
    assert_error(&daemon.post(&part), 503);
    assert!(start.elapsed() < PROMPT, "took {:?}", start.elapsed());
    drop(stalled);
}

#[test]
fn idle_connections_cannot_fill_the_server() {
    let daemon = Daemon::start(Options::default());
    let idle: Vec<UnixStream> = (0..256).map(|_| daemon.connect()).collect();
    thread::sleep(Duration::from_millis(100));
    assert_served_promptly(&daemon);
    drop(idle);
}

/// Records how many health checks ran at once, and the time left to evaluate.
#[derive(Default)]
struct Probe {
    running: AtomicUsize,
    most: AtomicUsize,
    left: Mutex<Option<Duration>>,
}

impl Evaluator for Probe {
    fn id(&self) -> &str {
        "probe"
    }
    fn evaluate(&self, _: &HookEvalRequest, ctx: &EvalContext) -> Result<Vec<Finding>, EvalError> {
        *self.left.lock().unwrap() = Some(ctx.deadline.saturating_duration_since(Instant::now()));
        Ok(Vec::new())
    }
    fn health(&self) -> HealthReport {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(30));
        self.running.fetch_sub(1, Ordering::SeqCst);
        HealthReport {
            component_id: "probe".into(),
            interface_id: None,
            status: HealthStatus::Healthy,
            reason: None,
            since: "2026-01-01T00:00:00Z".into(),
            counters: BTreeMap::new(),
            detail: Default::default(),
        }
    }
}

fn probed() -> (Arc<Probe>, Daemon) {
    let probe = Arc::new(Probe::default());
    let daemon = Daemon::start(Options {
        evaluators: vec![probe.clone()],
        ..Options::default()
    });
    (probe, daemon)
}

#[test]
fn status_calls_are_computed_a_few_at_a_time() {
    let (probe, daemon) = probed();
    thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| assert_eq!(daemon.get("/v1/system/plumbing").0, 200));
        }
    });
    let most = probe.most.load(Ordering::SeqCst);
    assert!((1..=2).contains(&most), "{most} at once");
}

#[test]
fn the_deadline_starts_when_the_request_has_arrived() {
    let (probe, daemon) = probed();
    let mut request = daemon.golden();
    request["payload"] = json!({
        "kind": "file_write",
        "path": "src/big.txt",
        "content": "\n".repeat(3 * 1024 * 1024),
    });
    let (status, reply) = daemon.post(request.to_string().as_bytes());
    assert_eq!(status, 200, "{reply}");
    // Decoding 6 MiB takes well over this, and counts.
    let used = Duration::from_secs(20) - probe.left.lock().unwrap().unwrap();
    assert!(used > Duration::from_millis(10), "used {used:?}");
}
