//! The hook server on a real socket, with or without telemetry.

// Each test binary uses its own part of this.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mcli_agent::auth::SystemPeer;
use mcli_agent::lifecycle::Instance;
use mcli_agent::server::{serve_observed, ServerConfig, MAX_BODY};
use mcli_core::{Env, McliHome};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::PolicySnapshot;
use mcli_telemetry::EventSink;
use serde_json::Value;

struct Vars(PathBuf);

impl Env for Vars {
    fn var(&self, key: &str) -> Option<std::ffi::OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

/// Socket paths are limited to about 100 bytes.
pub fn short_tempdir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    if dir.path().as_os_str().len() < 60 {
        return dir;
    }
    tempfile::tempdir_in("/tmp").unwrap()
}

pub fn home(dir: &Path) -> McliHome {
    let home = McliHome::resolve(&Vars(dir.join("h"))).unwrap();
    home.ensure().unwrap();
    home
}

pub struct Server {
    pub socket: PathBuf,
    // Dropping these stops the server.
    _stop: tokio::sync::oneshot::Sender<()>,
    _runtime: tokio::runtime::Runtime,
}

pub fn serve(home: &McliHome, sink: Option<Arc<dyn EventSink>>) -> Server {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let instance = Instance::acquire(home).unwrap().unwrap();
    let listener = {
        let _inside = runtime.enter();
        instance.listen().unwrap()
    };
    let config = ServerConfig {
        peers: Arc::new(SystemPeer),
        uid: rustix::process::geteuid().as_raw(),
        host: Arc::new(EvaluatorHost::new(
            Vec::new(),
            Arc::new(PolicySnapshot::default()),
            HostLimits::default(),
        )),
        max_body: MAX_BODY,
    };
    runtime.spawn(async move {
        let _instance = instance;
        serve_observed(listener, config, Duration::from_secs(1), sink, async {
            let _ = stopped.await;
        })
        .await
        .unwrap();
    });
    Server {
        socket: home.socket(),
        _stop: stop,
        _runtime: runtime,
    }
}

fn exchange(socket: &Path, request: &str) -> String {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"), "{reply}");
    body.to_string()
}

pub fn post(socket: &Path, body: &str) -> Value {
    let reply = exchange(
        socket,
        &format!(
            "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: mcli\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    serde_json::from_str(&reply).unwrap()
}

/// The golden request, in `workspace`.
pub fn request(workspace: &Path) -> Value {
    let mut request: Value =
        serde_json::from_str(include_str!("../../contracts/fixtures/golden/request.json")).unwrap();
    request["workspace_root"] = workspace.to_str().unwrap().into();
    request
}

pub fn ask(socket: &Path, workspace: &Path) -> Value {
    post(socket, &request(workspace).to_string())
}

pub fn plumbing(socket: &Path) -> String {
    exchange(
        socket,
        "GET /v1/system/plumbing HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\r\n",
    )
}
