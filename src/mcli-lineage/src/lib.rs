//! The local lineage store (plan 13): PROV-O records merged into SQLite, apart
//! from the telemetry WAL, and the graph that explains how something came to be.
//! Paths and commit ids stay in local tables that no export reads.

mod node;
mod store;
mod trace;

pub use store::{Local, ProvStore, PruneReport, Summary, SUMMARY_RULES};
pub use trace::{trace, Edge, LineageGraph, Node, Ref, Relation};

/// Most nodes one [`ProvStore::insert`] takes.
pub const MAX_INSERT_NODES: usize = 10_000;

#[derive(Debug)]
pub enum LineageError {
    /// A record was refused; nothing of its insert was kept.
    Invalid(String),
    Io(String),
    Sql(rusqlite::Error),
}

impl std::fmt::Display for LineageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "record refused: {why}"),
            Self::Io(why) => write!(f, "lineage store: {why}"),
            Self::Sql(e) => write!(f, "lineage store: {e}"),
        }
    }
}

impl std::error::Error for LineageError {}

impl From<rusqlite::Error> for LineageError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

pub type Result<T, E = LineageError> = std::result::Result<T, E>;
