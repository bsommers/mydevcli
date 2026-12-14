//! The local daemon: the socket adapter around `mcli-domain` for the hook API
//! (IF-06) and health (IF-09).

pub mod auth;
pub mod client;
pub mod daemon;
pub mod lifecycle;
pub mod paths;
pub mod server;
