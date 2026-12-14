//! The little the CLI asks of a running daemon.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use mcli_core::{ErrorCode, McliError, McliHome};
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 1024 * 1024;

/// The component reports from `GET /v1/system/plumbing`.
pub fn plumbing(home: &McliHome) -> Result<Vec<Value>, McliError> {
    let failed = |why: String| {
        McliError::new(
            ErrorCode::Unavailable,
            format!("the agent did not answer: {why}"),
        )
        .hint("mcli agent stop, then mcli agent start")
    };
    let mut socket = UnixStream::connect(home.socket()).map_err(|e| failed(e.to_string()))?;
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
