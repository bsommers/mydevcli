//! A throwaway user account for tests that run the real binary. Nothing here
//! inherits the caller's environment, so no test can reach the real home,
//! git config or assistant settings.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

pub const MCLI: &str = env!("CARGO_BIN_EXE_mcli");

/// Status and body for one request body.
pub type Reply = Arc<dyn Fn(&Value) -> (u16, Value) + Send + Sync>;

pub struct Sandbox {
    pub dir: tempfile::TempDir,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["user", "m/run"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        for sub in ["m", "m/run"] {
            chmod(&dir.path().join(sub), 0o700);
        }
        Self { dir }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(rel)
    }

    pub fn home(&self) -> PathBuf {
        self.path("user")
    }

    pub fn mcli_home(&self) -> PathBuf {
        self.path("m")
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home())
            .env("MCLI_HOME", self.mcli_home())
            .env("GIT_CONFIG_GLOBAL", self.home().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .current_dir(self.dir.path());
        command
    }

    pub fn mcli(&self, cwd: &Path, args: &[&str], stdin: &[u8]) -> Output {
        let mut command = self.command(MCLI);
        command.args(args).current_dir(cwd);
        feed(command, stdin)
    }

    pub fn git(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = self.command("git");
        command.args(args).current_dir(cwd);
        feed(command, b"")
    }

    pub fn git_ok(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.git(cwd, args);
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn repo(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        std::fs::create_dir_all(&path).unwrap();
        self.git_ok(&path, &["init", "-q", "-b", "main"]);
        path
    }

    /// Make the daemon unstartable: it cannot replace a directory with its
    /// socket, and nothing can connect to one.
    pub fn keep_daemon_down(&self) {
        std::fs::create_dir_all(self.mcli_home().join("run/mcli.sock")).unwrap();
    }

    pub fn critical(&self, workspace: &Path) {
        let policy = json!({
            "api_version": "v1",
            "classes": {"standard": "warn", "critical": "fail_closed"},
            "workspaces": {workspace.to_str().unwrap(): "critical"},
        });
        write(
            &self.mcli_home().join("policy-fallback.json"),
            &policy.to_string(),
        );
    }

    /// A stand-in daemon; returns the requests it has received.
    pub fn fake_daemon(&self, reply: Reply) -> Arc<Mutex<Vec<Value>>> {
        let listener = UnixListener::bind(self.mcli_home().join("run/mcli.sock")).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut bytes = Vec::new();
                let mut chunk = [0; 65536];
                let body = loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(body) = whole_body(&bytes) {
                        break Some(body);
                    }
                    if n == 0 {
                        break None;
                    }
                };
                let Some(body) = body else { continue };
                let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let (status, mut answer) = reply(&request);
                if answer.get("request_id").is_some() {
                    answer["request_id"] = request["request_id"].clone();
                }
                // Only hook evaluations; a commit report has no trigger.
                if request.get("trigger").is_some() {
                    log.lock().unwrap().push(request);
                }
                let answer = answer.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        seen
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // A real daemon may have been started by a shim.
        if self.mcli_home().join("run/mcli.pid").exists() {
            self.mcli(self.dir.path(), &["agent", "stop"], b"");
        }
    }
}

fn whole_body(bytes: &[u8]) -> Option<Vec<u8>> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
    let length: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    (bytes.len() >= end + length).then(|| bytes[end..end + length].to_vec())
}

pub fn response(decision: &str, findings: Value) -> Value {
    json!({
        "api_version": "v1", "request_id": "x", "decision": decision, "mode": "enforce",
        "findings": findings, "patch": null, "remediation_pattern": null,
        "escalation": null, "degraded": [], "config_revision": "rev-0",
    })
}

pub fn answering(decision: &'static str, message: &'static str) -> Reply {
    Arc::new(move |_| {
        let findings = if message.is_empty() {
            json!([])
        } else {
            json!([{"rule_id": "r1", "severity": "high", "message": message}])
        };
        (200, response(decision, findings))
    })
}

pub fn allow() -> Reply {
    answering("allow", "")
}

pub fn feed(mut command: Command, stdin: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut pipe = child.stdin.take().unwrap();
    let input = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&input);
    });
    let out = child.wait_with_output().expect("wait");
    writer.join().unwrap();
    out
}

pub fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

pub fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

pub fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

pub fn script(path: &Path, body: &str) {
    write(path, &format!("#!/bin/sh\n{body}\n"));
    chmod(path, 0o755);
}

/// Every file below `root`, by relative path, with its bytes and mode.
pub fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u32)> {
    let mut files = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if meta.is_dir() {
                files.insert(rel, (Vec::new(), 0));
                todo.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap_or_default();
                files.insert(rel, (bytes, meta.permissions().mode()));
            }
        }
    }
    files
}
