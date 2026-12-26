//! The local daemon: the socket adapter around `mcli-domain` for the hook API
//! (IF-06) and health (IF-09).

pub mod auth;
pub mod client;
pub mod daemon;
pub mod fallback;
pub mod lifecycle;
pub mod lineage;
pub mod org;
pub mod paths;
mod patterns;
mod record;
pub mod rules;
pub mod server;
pub mod settings;
pub mod writes;
