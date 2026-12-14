//! Plan 03: single instance, stale files and load, with real processes.

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use mcli_agent::auth::SystemPeer;
use mcli_agent::daemon::raise_fd_limit;
use mcli_agent::lifecycle::{running, stop, Instance};
use mcli_agent::server::{serve, ServerConfig, MAX_BODY};
use mcli_core::{Env, McliHome};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use rustix::fs::{fcntl_lock, flock, FlockOperation};

const CHILD_HOME: &str = "MCLI_TEST_DAEMON_HOME";
const SLOW_HOME: &str = "MCLI_TEST_SLOW_DAEMON_HOME";

struct OneVar(PathBuf);

impl Env for OneVar {
    fn var(&self, key: &str) -> Option<OsString> {
        (key == "MCLI_HOME").then(|| self.0.clone().into())
    }
}

fn home_at(root: &Path) -> McliHome {
    McliHome::resolve(&OneVar(root.to_path_buf())).unwrap()
}

/// Socket paths are limited to about 100 bytes.
fn temp_home() -> (tempfile::TempDir, McliHome) {
    // 200 clients and the other tests share this process.
    raise_fd_limit();
    let mut dir = tempfile::tempdir().unwrap();
    if dir.path().as_os_str().len() >= 60 {
        dir = tempfile::tempdir_in("/tmp").unwrap();
    }
    let home = home_at(&dir.path().join("h"));
    (dir, home)
}

async fn run_daemon(instance: Instance) {
    raise_fd_limit();
    let listener = instance.listen().unwrap();
    println!("MCLI serving");
    let config = ServerConfig {
        peers: Arc::new(SystemPeer),
        uid: rustix::process::geteuid().as_raw(),
        host: Arc::new(EvaluatorHost::new(
            Vec::new(),
            Arc::default(),
            HostLimits::default(),
        )),
        max_body: MAX_BODY,
    };
    serve(listener, config, std::future::pending())
        .await
        .unwrap();
}

/// Not a test on its own: the daemon process the tests below start.
#[test]
fn daemon_child() {
    let Some(root) = std::env::var_os(CHILD_HOME) else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    match Instance::acquire(&home_at(Path::new(&root))).unwrap() {
        Some(instance) => runtime.block_on(run_daemon(instance)),
        None => println!("MCLI busy"),
    }
}

/// A process we started, killed when the test is done with it.
struct Owned(Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_child(home: &McliHome) -> Owned {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["daemon_child", "--exact", "--nocapture"])
        .env(CHILD_HOME, home.root())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    Owned(child)
}

/// Whether the child became the daemon.
fn serving(child: &mut Owned) -> bool {
    let out = BufReader::new(child.0.stdout.as_mut().unwrap());
    for line in out.lines() {
        let line = line.unwrap();
        if line.contains("MCLI serving") {
            return true;
        }
        if line.contains("MCLI busy") {
            return false;
        }
    }
    panic!("child said nothing");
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

fn exchange(socket: &Path, request: &str) -> String {
    let mut stream = connect_queued(socket);
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

const PLUMBING: &str = "GET /v1/system/plumbing HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

// 03-TC-05
#[test]
fn daemons_started_at_once_leave_exactly_one_and_replace_a_stale_socket() {
    let (_dir, home) = temp_home();
    home.ensure().unwrap();
    // A dead daemon's socket: the file stays when the listener goes.
    drop(UnixListener::bind(home.socket()).unwrap());
    // Another test's fork can hold a copy of the listener until it execs.
    let deadline = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(home.socket()).is_ok() {
        assert!(Instant::now() < deadline, "the socket is still served");
        thread::sleep(Duration::from_millis(5));
    }

    let mut children: Vec<Owned> = (0..6).map(|_| spawn_child(&home)).collect();
    let won: Vec<u32> = children
        .iter_mut()
        .filter_map(|c| serving(c).then(|| c.0.id()))
        .collect();
    assert_eq!(won.len(), 1, "{won:?}");
    assert_eq!(running(&home).unwrap(), Some(won[0]));
    assert!(exchange(&home.socket(), PLUMBING).starts_with("HTTP/1.1 200"));
    assert_eq!(mode(&home.socket()), 0o600);
}

// 03-TC-05
#[test]
fn contenders_in_one_process_get_one_instance() {
    let (_dir, home) = temp_home();
    for _ in 0..20 {
        let gate = Barrier::new(8);
        let got: Vec<Option<Instance>> = thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        Instance::acquire(&home).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(got.iter().flatten().count(), 1);
    }
}

#[test]
fn looking_from_the_holder_keeps_the_lock_and_drop_removes_the_files() {
    let (_dir, home) = temp_home();
    let pid_file = home.root().join("run/mcli.pid");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let instance = Instance::acquire(&home).unwrap().unwrap();
    let listener = runtime.block_on(async { instance.listen().unwrap() });
    for _ in 0..3 {
        assert_eq!(running(&home).unwrap(), Some(std::process::id()));
        assert!(Instance::acquire(&home).unwrap().is_none());
    }
    // Another process must still see the kernel lock.
    let mut other = spawn_child(&home);
    assert!(!serving(&mut other));
    let text = fs::read_to_string(&pid_file);
    assert_eq!(text.unwrap().trim(), std::process::id().to_string());

    drop(listener);
    drop(instance);
    assert!(!home.socket().exists() && !pid_file.exists());
    assert_eq!(running(&home).unwrap(), None);
    assert!(Instance::acquire(&home).unwrap().is_some());
}

// 03-TC-06
#[test]
fn a_stale_pid_file_never_gets_its_process_signalled() {
    let (_dir, home) = temp_home();
    assert_eq!(running(&home).unwrap(), None);
    assert!(!stop(&home).unwrap());

    home.ensure().unwrap();
    let mut bystander = Owned(Command::new("sleep").arg("60").spawn().unwrap());
    fs::write(
        home.root().join("run/mcli.pid"),
        format!("{}\n", bystander.0.id()),
    )
    .unwrap();
    assert_eq!(running(&home).unwrap(), None);
    assert!(!stop(&home).unwrap());
    thread::sleep(Duration::from_millis(100));
    assert!(bystander.0.try_wait().unwrap().is_none());
}

// 03-TC-06: the file lies while a daemon runs, as after pid reuse.
#[test]
fn stop_signals_the_lock_holder_whatever_the_pid_file_says() {
    let (_dir, home) = temp_home();
    let mut daemon = spawn_child(&home);
    assert!(serving(&mut daemon));
    let mut bystander = Owned(Command::new("sleep").arg("60").spawn().unwrap());
    fs::write(
        home.root().join("run/mcli.pid"),
        format!("{}\n", bystander.0.id()),
    )
    .unwrap();

    assert_eq!(running(&home).unwrap(), Some(daemon.0.id()));
    assert!(stop(&home).unwrap());
    let status = daemon.0.wait().unwrap();
    assert_eq!(status.signal(), Some(15));
    assert!(bystander.0.try_wait().unwrap().is_none());
    assert_eq!(running(&home).unwrap(), None);

    // What the killed daemon left behind does not block the next one.
    let mut next = spawn_child(&home);
    assert!(serving(&mut next));
    assert!(exchange(&home.socket(), PLUMBING).starts_with("HTTP/1.1 200"));
}

// 03-TC-08
#[test]
fn two_hundred_concurrent_requests_are_all_answered() {
    let (dir, home) = temp_home();
    let mut daemon = spawn_child(&home);
    assert!(serving(&mut daemon));
    let body = serde_json::json!({
        "api_version": "v1",
        "request_id": "load",
        "trace_id": "0".repeat(32),
        "trigger": "PreToolUse",
        "workspace_root": dir.path(),
        "actor": { "surface": "test", "surface_version": "1" },
        "payload": { "kind": "file_write", "path": "a.txt", "content": "x".repeat(200 * 1024) },
    })
    .to_string();
    let request = format!(
        "POST /v1/hooks/evaluate HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let gate = Barrier::new(200);
    thread::scope(|scope| {
        for _ in 0..200 {
            scope.spawn(|| {
                gate.wait();
                let reply = exchange(&home.socket(), &request);
                assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
                assert!(reply.contains("\"request_id\":\"load\""), "{reply}");
            });
        }
    });
}

/// The instance lock alone: a daemon that has not yet taken its record lock.
fn flocked(home: &McliHome, operation: FlockOperation) -> fs::File {
    home.ensure().unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(home.root().join("run/mcli.lock"))
        .unwrap();
    flock(&lock, operation).unwrap();
    lock
}

#[test]
fn a_held_instance_lock_is_never_reported_as_no_daemon() {
    let (_dir, home) = temp_home();
    let lock = flocked(&home, FlockOperation::LockExclusive);
    assert!(running(&home).is_err());
    assert!(stop(&home).is_err());
    drop(lock);
    assert_eq!(running(&home).unwrap(), None);
}

/// Not a test on its own: a daemon that is slow between its two locks.
#[test]
fn slow_daemon_child() {
    let Some(root) = std::env::var_os(SLOW_HOME) else {
        return;
    };
    let home = home_at(Path::new(&root));
    let _lock = flocked(&home, FlockOperation::LockExclusive);
    println!("MCLI flocked");
    thread::sleep(Duration::from_millis(100));
    let pid_file = fs::File::create(home.root().join("run/mcli.pid")).unwrap();
    fcntl_lock(&pid_file, FlockOperation::NonBlockingLockExclusive).unwrap();
    thread::sleep(Duration::from_secs(60));
}

#[test]
fn stop_finds_a_daemon_that_is_still_starting() {
    let (_dir, home) = temp_home();
    let mut daemon = Owned(
        Command::new(std::env::current_exe().unwrap())
            .args(["slow_daemon_child", "--exact", "--nocapture"])
            .env(SLOW_HOME, home.root())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = BufReader::new(daemon.0.stdout.as_mut().unwrap());
    assert!(out.lines().any(|l| l.unwrap().contains("MCLI flocked")));
    assert!(stop(&home).unwrap());
    assert_eq!(daemon.0.wait().unwrap().signal(), Some(15));
}

#[test]
fn a_momentary_probe_does_not_turn_a_daemon_away() {
    let (_dir, home) = temp_home();
    let probe = flocked(&home, FlockOperation::LockShared);
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        drop(probe);
    });
    assert!(Instance::acquire(&home).unwrap().is_some());
    release.join().unwrap();
}
