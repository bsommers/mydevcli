//! `mcli mcp serve` (plan 09): pinned patterns, deterministic injection and
//! approved upstream tools, offered to an assistant.
//!
//! A driving adapter (ADR 0005): it holds no policy. Everything an assistant
//! sends is untrusted; where it may write is fixed by the directory the server
//! was started in and the roots its client declares.

mod admin;
mod events;
mod org;
mod server;
mod state;
pub mod upstream;
mod workspace;

/// Shared with the server, so both sides speak one version of the protocol types.
pub use rmcp;
pub use server::{run_stdio, serve, Approved, Config, McliServer, ServeError};
