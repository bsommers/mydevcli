//! Only our own user may call the API.

use std::io;

use tokio::net::UnixStream;

/// Where a connection's user id comes from; faked in tests.
pub trait PeerCredentials: Send + Sync {
    fn uid(&self, stream: &UnixStream) -> io::Result<u32>;
}

/// The kernel's answer.
pub struct SystemPeer;

impl PeerCredentials for SystemPeer {
    fn uid(&self, stream: &UnixStream) -> io::Result<u32> {
        Ok(stream.peer_cred()?.uid())
    }
}

/// An unreadable credential is a refusal.
pub fn allowed(peer: io::Result<u32>, me: u32) -> bool {
    matches!(peer, Ok(uid) if uid == me)
}
