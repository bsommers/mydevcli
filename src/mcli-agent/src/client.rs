//! The little the CLI asks of a running daemon.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use mcli_contracts::{ErrorBody, HookEvalRequest, HookEvalResponse, OrgMcpResponse};
use mcli_core::{ErrorCode, McliError, McliHome};
use serde::Serialize;
use serde_json::Value;

use crate::lineage::{CommitRecord, InjectionRecord, McpRecord};
use crate::server::BYPASS_HEADER;

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 1024 * 1024;
/// A patch can be as large as the file it is for.
const MAX_VERDICT: u64 = 16 * 1024 * 1024;

/// How long a refused connection is retried.
const QUEUE_WAIT: Duration = Duration::from_millis(100);

/// BSD kernels refuse a connection when the accept queue is full (macOS: 128);
/// Linux makes the caller wait. A missing socket fails at once.
fn connect(home: &McliHome) -> std::io::Result<UnixStream> {
    let until = Instant::now() + QUEUE_WAIT;
    loop {
        match UnixStream::connect(home.socket()) {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused && Instant::now() < until => {
                thread::sleep(Duration::from_millis(5));
            }
            stream => return stream,
        }
    }
}

/// Why an evaluation produced no verdict.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The agent could not be reached, or answered 503.
    Unreachable(String),
    /// The agent answered, and no rule ran.
    Refused(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Unreachable(e) => write!(f, "the agent is not reachable ({e})"),
            Failure::Refused(e) => write!(f, "the agent refused the request ({e})"),
        }
    }
}

/// `POST /v1/hooks/evaluate`. Blocking, with no async runtime.
pub fn evaluate(home: &McliHome, request: &HookEvalRequest) -> Result<HookEvalResponse, Failure> {
    let body = serde_json::to_vec(request).map_err(|e| Failure::Refused(e.to_string()))?;
    verdict(&post(home, "/v1/hooks/evaluate", &body)?)
}

/// As `evaluate`, asking for bypassable rules to only record.
pub fn evaluate_bypassing(
    home: &McliHome,
    request: &HookEvalRequest,
) -> Result<HookEvalResponse, Failure> {
    let body = serde_json::to_vec(request).map_err(|e| Failure::Refused(e.to_string()))?;
    let extra = format!("{BYPASS_HEADER}: 1\r\n");
    verdict(&send(home, "POST", "/v1/hooks/evaluate", &extra, &body)?)
}

fn verdict(answer: &str) -> Result<HookEvalResponse, Failure> {
    serde_json::from_str(answer).map_err(|_| Failure::Refused("unreadable verdict".into()))
}

/// `GET /v1/config`, and `PUT` or `DELETE /v1/config/local/{key}`. `target` is
/// the path and query, already encoded.
pub fn config(home: &McliHome, method: &str, target: &str, body: &[u8]) -> Result<Value, Failure> {
    let answer = send(home, method, target, "", body)?;
    serde_json::from_str(&answer).map_err(|_| Failure::Refused("unreadable answer".into()))
}

/// `GET /v1/org/mcp`: the organisation's approved servers, as the daemon
/// verified them.
pub fn org_mcp(home: &McliHome) -> Result<OrgMcpResponse, Failure> {
    let answer = send(home, "GET", "/v1/org/mcp", "", &[])?;
    serde_json::from_str(&answer).map_err(|_| Failure::Refused("unreadable answer".into()))
}

/// `POST /v1/commits`. Returns what the daemon could not record.
pub fn record_commit(home: &McliHome, record: &CommitRecord) -> Result<Vec<String>, Failure> {
    report(home, "/v1/commits", record)
}

/// `POST /v1/patterns/injected`, as `record_commit`.
pub fn record_injection(home: &McliHome, record: &InjectionRecord) -> Result<Vec<String>, Failure> {
    report(home, "/v1/patterns/injected", record)
}

/// `POST /v1/mcp/events`, as `record_commit`.
pub fn record_mcp(home: &McliHome, record: &McpRecord) -> Result<Vec<String>, Failure> {
    report(home, "/v1/mcp/events", record)
}

fn report(home: &McliHome, path: &str, record: &impl Serialize) -> Result<Vec<String>, Failure> {
    let body = serde_json::to_vec(record).map_err(|e| Failure::Refused(e.to_string()))?;
    let answer = post(home, path, &body)?;
    let answer: Value =
        serde_json::from_str(&answer).map_err(|_| Failure::Refused("unreadable answer".into()))?;
    let degraded = answer["degraded"].as_array().into_iter().flatten();
    Ok(degraded
        .filter_map(|d| d.as_str().map(str::to_owned))
        .collect())
}

/// The body of a 200 answer.
fn post(home: &McliHome, path: &str, body: &[u8]) -> Result<String, Failure> {
    send(home, "POST", path, "", body)
}

fn send(
    home: &McliHome,
    method: &str,
    path: &str,
    extra: &str,
    body: &[u8],
) -> Result<String, Failure> {
    let down = |e: std::io::Error| Failure::Unreachable(e.to_string());
    let mut socket = connect(home).map_err(down)?;
    socket.set_read_timeout(Some(TIMEOUT)).map_err(down)?;
    socket.set_write_timeout(Some(TIMEOUT)).map_err(down)?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: mcli\r\nContent-Type: application/json\r\n\
         {extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    // A refusal can arrive before the whole body is taken, so read regardless.
    let sent = socket
        .write_all(head.as_bytes())
        .and_then(|()| socket.write_all(body));
    let mut reply = Vec::new();
    let read = socket.take(MAX_VERDICT).read_to_end(&mut reply);
    let reply = String::from_utf8_lossy(&reply);
    let Some((head, body)) = reply.split_once("\r\n\r\n") else {
        let why = sent.err().or(read.err()).map(|e| e.to_string());
        return Err(Failure::Unreachable(
            why.unwrap_or_else(|| "incomplete reply".into()),
        ));
    };
    match head.split_whitespace().nth(1) {
        Some("200") => Ok(body.to_owned()),
        status => {
            let message = serde_json::from_str::<ErrorBody>(body)
                .map(|b| b.error.message)
                .unwrap_or_default();
            let status = status.unwrap_or("?");
            let why = format!("{status} {message}");
            Err(if status == "503" {
                Failure::Unreachable(why)
            } else {
                Failure::Refused(why)
            })
        }
    }
}

/// The component reports from `GET /v1/system/plumbing`.
pub fn plumbing(home: &McliHome) -> Result<Vec<Value>, McliError> {
    let failed = |why: String| {
        McliError::new(
            ErrorCode::Unavailable,
            format!("the agent did not answer: {why}"),
        )
        .hint("mcli agent stop, then mcli agent start")
    };
    let mut socket = connect(home).map_err(|e| failed(e.to_string()))?;
    socket
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| socket.set_write_timeout(Some(TIMEOUT)))
        .and_then(|()| {
            socket.write_all(
                b"GET /v1/system/plumbing HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\r\n",
            )
        })
        .map_err(|e| failed(e.to_string()))?;
    let mut reply = String::new();
    socket
        .take(MAX_REPLY)
        .read_to_string(&mut reply)
        .map_err(|e| failed(e.to_string()))?;
    let (head, body) = reply
        .split_once("\r\n\r\n")
        .ok_or_else(|| failed("incomplete reply".into()))?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err(failed(head.lines().next().unwrap_or_default().into()));
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["components"].as_array().cloned())
        .ok_or_else(|| failed("unreadable health report".into()))
}
