//! Plan 05 with the real binary: daemon, collector and the `telemetry` commands.

#[path = "../fixtures/otlp.rs"]
mod otlp;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

/// A temporary `HOME` with its own `MCLI_HOME`; stops the daemon when dropped.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("shop")).unwrap();
        std::fs::write(
            dir.path().join(".gitconfig"),
            "[user]\n\temail = canary.dev@example.test\n",
        )
        .unwrap();
        Self { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("m")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mcli"));
        command
            .args(args)
            .env("HOME", self.dir.path())
            .env("MCLI_HOME", self.home())
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("XDG_CONFIG_HOME");
        command
    }

    fn mcli(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run mcli")
    }

    fn stdout(&self, args: &[&str]) -> String {
        let out = self.mcli(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn configure(&self, config: &str) {
        let dir = self.home().join("telemetry");
        // Whatever the umask, `mcli` refuses a home others can write.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        std::fs::write(dir.join("config.json"), config).unwrap();
    }

    fn hook(&self) {
        let mut request: Value =
            serde_json::from_str(include_str!("../../contracts/fixtures/golden/request.json"))
                .unwrap();
        request["workspace_root"] = self.dir.path().join("shop").to_str().unwrap().into();
        request["payload"] = serde_json::json!({
            "kind": "file_write", "path": "CANARY-file.ts", "content": "const CANARY_code = 1",
        });
        let body = request.to_string();
        let mut socket = UnixStream::connect(self.home().join("run/mcli.sock")).unwrap();
        write!(
            socket,
            "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    }

    fn stats(&self) -> Value {
        serde_json::from_str(&self.stdout(&["stats", "--json"])).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.mcli(&["agent", "stop"]);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn show_is_exactly_what_the_collector_receives() {
    let sandbox = Sandbox::new();
    let collector = otlp::Collector::start();
    collector.status.store(503, Ordering::SeqCst);
    sandbox.configure(&format!(
        r#"{{"endpoint":"{}","flush_secs":[1,1]}}"#,
        collector.endpoint
    ));
    sandbox.stdout(&["agent", "start"]);
    for _ in 0..3 {
        sandbox.hook();
    }
    wait_until("events", || sandbox.stats()["queued"] == 3);
    let shown = sandbox.stdout(&["telemetry", "show"]);
    assert_eq!(shown.lines().count(), 3);
    assert_eq!(
        sandbox.stdout(&["telemetry", "show", "--last", "1"]).trim(),
        shown.lines().last().unwrap()
    );
    let array: Value =
        serde_json::from_str(&sandbox.stdout(&["telemetry", "show", "--json"])).unwrap();
    assert_eq!(array.as_array().unwrap().len(), 3);
    for needle in ["CANARY", "canary", "example.test", "shop"] {
        assert!(!shown.contains(needle), "{needle}: {shown}");
    }
    let status = sandbox.stdout(&["agent", "status"]);
    assert!(status.contains("telemetry        degraded"), "{status}");

    collector.status.store(200, Ordering::SeqCst);
    wait_until("delivery", || collector.envelopes().len() >= 3);
    assert_eq!(collector.envelopes(), shown.lines().collect::<Vec<_>>());
    wait_until("acknowledgement", || sandbox.stats()["queued"] == 0);
    let stats = sandbox.stats();
    assert_eq!(
        (&stats["events"], &stats["exported"]),
        (&3.into(), &3.into())
    );
    assert_eq!(stats["decisions"]["allow"], 3);
    assert!(stats["latency_ms"]["p95"].is_number(), "{stats}");
    assert!(sandbox.stdout(&["stats"]).contains("decisions"));
}

#[test]
fn off_stops_sending_and_keeps_recording() {
    let sandbox = Sandbox::new();
    let collector = otlp::Collector::start();
    sandbox.configure(&format!(
        r#"{{"endpoint":"{}","flush_secs":[1,1]}}"#,
        collector.endpoint
    ));
    let off = sandbox.stdout(&["telemetry", "off", "--json"]);
    assert_eq!(off.trim(), r#"{"export":false}"#);
    sandbox.stdout(&["agent", "start"]);
    sandbox.hook();
    wait_until("the event", || sandbox.stats()["queued"] == 1);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(collector.connections.load(Ordering::SeqCst), 0);
    assert_eq!(sandbox.stats()["endpoint"], Value::Null);
}

/// 05-TC-08 end to end. Proxy and OpenTelemetry variables that point somewhere
/// must not make the daemon call out.
#[test]
fn a_daemon_with_no_endpoint_connects_nowhere() {
    let sandbox = Sandbox::new();
    let trap = otlp::Collector::start();
    sandbox.configure(r#"{"flush_secs":[1,1]}"#);
    let mut start = sandbox.command(&["agent", "start"]);
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "OTEL_EXPORTER_OTLP_ENDPOINT",
    ] {
        start.env(key, &trap.endpoint);
    }
    assert!(start.status().unwrap().success());
    sandbox.hook();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(trap.connections.load(Ordering::SeqCst), 0);
    assert_eq!(sandbox.stats()["queued"], 1);
}

#[test]
fn tail_follows_new_events() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["agent", "start"]);
    let mut tail = sandbox
        .command(&["telemetry", "tail", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = BufReader::new(tail.stdout.take().unwrap());
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let mut line = None;
    wait_until("a line from tail", || {
        sandbox.hook();
        line = lines.recv_timeout(Duration::from_millis(200)).ok();
        line.is_some()
    });
    let _ = tail.kill();
    let _ = tail.wait();
    let event: Value = serde_json::from_str(&line.unwrap()).unwrap();
    assert_eq!(event["event_type"], "hook.evaluated");
}

#[test]
fn commands_on_a_fresh_home_report_nothing_and_create_nothing() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.stdout(&["telemetry", "show"]), "");
    assert_eq!(sandbox.stats()["events"], 0);
    assert!(!Path::new(&sandbox.home()).exists());
}
