//! SQLite behind the graph. `nodes` holds every id seen, declared or only
//! referenced, with the kinds it must have; `edges` belong to their subject.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;

use crate::node::{self, check_iri, Parsed, ACTIVITY, ENTITY, TYPES};
use crate::{LineageError, Result, MAX_INSERT_NODES};

const MAX_INSERT_LINKS: usize = 100_000;
const MAX_PATH: usize = 4096;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY, kind INTEGER NOT NULL, types INTEGER NOT NULL,
    declared INTEGER NOT NULL, started TEXT, ended TEXT, outcome TEXT,
    concepts TEXT NOT NULL DEFAULT '', recorded_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS nodes_recorded ON nodes (recorded_at);
CREATE TABLE IF NOT EXISTS edges (
    src TEXT NOT NULL, pred INTEGER NOT NULL, dst TEXT NOT NULL, plan TEXT NOT NULL,
    PRIMARY KEY (src, pred, dst, plan)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS paths (
    path TEXT NOT NULL, entity TEXT NOT NULL, recorded_at INTEGER NOT NULL,
    PRIMARY KEY (path, entity));
CREATE INDEX IF NOT EXISTS paths_entity ON paths (entity);
CREATE TABLE IF NOT EXISTS commits (
    commit_id TEXT NOT NULL, entity TEXT NOT NULL, PRIMARY KEY (commit_id, entity));
CREATE INDEX IF NOT EXISTS commits_entity ON commits (entity);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);
";

/// What stays on this machine. Each id named here is an entity.
#[derive(Debug, Clone)]
pub struct Local {
    /// Entity IRI and the path it had.
    pub paths: Vec<(String, String)>,
    /// Entity IRI and the commit id that holds it.
    pub commit: Option<(String, String)>,
    pub recorded_at: SystemTime,
}

/// What pruning has removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneReport {
    pub nodes: u64,
    pub edges: u64,
    /// Records last seen before this may be missing.
    pub older_than: SystemTime,
}

/// What the store holds, counted: no paths, no content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub activities: u64,
    /// Outcome (`unknown` if none was recorded) and how many activities had it.
    pub outcomes: Vec<(String, u64)>,
    /// Rule id and the activities that used it, most first.
    pub rules: Vec<(String, u64)>,
}

/// Most rules a [`Summary`] lists.
pub const SUMMARY_RULES: usize = 50;

pub struct ProvStore {
    pub(crate) conn: Connection,
}

fn millis(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

/// A 0700 directory of this user holding a 0600 file, neither made by a link.
fn private_file(path: &Path) -> Result<()> {
    let io = |e: std::io::Error| LineageError::Io(format!("{}: {e}", path.display()));
    let refuse = |why: &str| Err(LineageError::Io(format!("{}: {why}", path.display())));
    let me = rustix::process::geteuid().as_raw();
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => return refuse("has no directory"),
    };
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io)?;
    if fs::metadata(dir).map_err(io)?.uid() != me {
        return refuse("its directory belongs to another user");
    }
    fs::set_permissions(dir, Permissions::from_mode(0o700)).map_err(io)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return refuse("is not a regular file"),
        Ok(meta) if meta.uid() != me => return refuse("belongs to another user"),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(e)),
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .map_err(io)?;
    // SQLite gives its side files the mode of this one.
    fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(io)
}

fn meta(conn: &Connection, key: &str) -> Result<i64> {
    let value = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    Ok(value.unwrap_or(0))
}

fn add_meta(conn: &Connection, key: &str, n: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO meta VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = value + ?2",
        params![key, n],
    )?;
    Ok(())
}

/// Note that `id` exists with at least these kinds, and refuse an id that would
/// be both an entity and an activity, whenever each was learned.
fn touch(tx: &Transaction, id: &str, kind: u8, at: i64) -> Result<()> {
    let kind: u8 = tx
        .prepare_cached(
            "INSERT INTO nodes (id, kind, types, declared, recorded_at)
             VALUES (?1, ?2, 0, 0, ?3)
             ON CONFLICT (id) DO UPDATE SET
                 kind = kind | ?2, recorded_at = max(recorded_at, ?3)
             RETURNING kind",
        )?
        .query_row(params![id, kind, at], |r| r.get(0))?;
    if kind & ENTITY != 0 && kind & ACTIVITY != 0 {
        return Err(LineageError::Invalid(format!(
            "{id} would be both an entity and an activity"
        )));
    }
    Ok(())
}

fn declare(tx: &Transaction, node: &Parsed, at: i64) -> Result<()> {
    let kind = TYPES
        .iter()
        .enumerate()
        .filter(|(bit, _)| node.types & (1 << bit) != 0)
        .fold(0, |kind, (_, (_, k))| kind | k);
    touch(tx, &node.id, kind, at)?;
    let old: String = tx
        .prepare_cached("SELECT concepts FROM nodes WHERE id = ?1")?
        .query_row([&node.id], |r| r.get(0))?;
    let concepts: BTreeSet<&str> = old
        .split_whitespace()
        .chain(node.concepts.iter().map(String::as_str))
        .collect();
    let concepts = concepts.into_iter().collect::<Vec<_>>().join(" ");
    // The first value recorded stands.
    tx.prepare_cached(
        "UPDATE nodes SET declared = 1, types = types | ?2, started = coalesce(started, ?3),
             ended = coalesce(ended, ?4), outcome = coalesce(outcome, ?5), concepts = ?6
         WHERE id = ?1",
    )?
    .execute(params![
        node.id,
        node.types,
        node.started,
        node.ended,
        node.outcome,
        concepts
    ])?;
    for link in &node.links {
        let (subject, object) = link.relation.kinds();
        touch(tx, &node.id, subject, at)?;
        if !link.target.is_empty() {
            touch(tx, &link.target, object, at)?;
        }
        if !link.plan.is_empty() {
            touch(tx, &link.plan, ENTITY, at)?;
        }
        tx.prepare_cached("INSERT OR IGNORE INTO edges VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![
                node.id,
                link.relation as u8,
                link.target,
                link.plan
            ])?;
    }
    Ok(())
}

impl ProvStore {
    /// Create or open the store.
    pub fn open(path: &Path) -> Result<Self> {
        private_file(path)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Merge PROV JSON-LD nodes, all or none. Merging a record again changes
    /// nothing.
    pub fn insert(&mut self, graph: &[Value], local: &Local) -> Result<()> {
        if graph.len() > MAX_INSERT_NODES || local.paths.len() > MAX_INSERT_NODES {
            return Err(LineageError::Invalid("too many records at once".into()));
        }
        let nodes: Vec<Parsed> = graph.iter().map(node::parse).collect::<Result<_>>()?;
        if nodes.iter().map(|n| n.links.len()).sum::<usize>() > MAX_INSERT_LINKS {
            return Err(LineageError::Invalid("too many relations at once".into()));
        }
        for (entity, path) in &local.paths {
            check_iri(entity)?;
            if path.is_empty() || path.len() > MAX_PATH || path.contains('\0') {
                return Err(LineageError::Invalid("a path is empty or too long".into()));
            }
        }
        if let Some((entity, commit)) = &local.commit {
            check_iri(entity)?;
            let hex =
                (4..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit());
            if !hex {
                return Err(LineageError::Invalid("a commit id is not hex".into()));
            }
        }
        let at = millis(local.recorded_at);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for node in &nodes {
            declare(&tx, node, at)?;
        }
        for (entity, path) in &local.paths {
            touch(&tx, entity, ENTITY, at)?;
            tx.execute(
                "INSERT INTO paths VALUES (?1, ?2, ?3)
                 ON CONFLICT (path, entity) DO UPDATE SET recorded_at = max(recorded_at, ?3)",
                params![path, entity, at],
            )?;
        }
        if let Some((entity, commit)) = &local.commit {
            touch(&tx, entity, ENTITY, at)?;
            tx.execute(
                "INSERT OR IGNORE INTO commits VALUES (?1, ?2)",
                params![commit.to_ascii_lowercase(), entity],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Count records that never reached the store.
    pub fn note_gap(&mut self, n: u64) -> Result<()> {
        add_meta(&self.conn, "gaps", i64::try_from(n).unwrap_or(i64::MAX))
    }

    pub fn gap_count(&self) -> Result<u64> {
        Ok(meta(&self.conn, "gaps")?.unsigned_abs())
    }

    /// Everything pruned over the life of the store, if anything was.
    pub fn last_prune(&self) -> Result<Option<PruneReport>> {
        let before = meta(&self.conn, "prune_before")?.unsigned_abs();
        if before == 0 {
            return Ok(None);
        }
        Ok(Some(PruneReport {
            nodes: meta(&self.conn, "prune_nodes")?.unsigned_abs(),
            edges: meta(&self.conn, "prune_edges")?.unsigned_abs(),
            older_than: UNIX_EPOCH + Duration::from_millis(before),
        }))
    }

    /// Remove records last seen before `older_than`. The report returned is of
    /// this call; [`Self::last_prune`] keeps the total.
    pub fn prune(&mut self, older_than: SystemTime) -> Result<PruneReport> {
        let cutoff = millis(older_than);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        const OLD: &str = "(SELECT id FROM nodes WHERE recorded_at < ?1)";
        let edges = tx.execute(&format!("DELETE FROM edges WHERE src IN {OLD}"), [cutoff])?;
        tx.execute(
            &format!("DELETE FROM paths WHERE entity IN {OLD}"),
            [cutoff],
        )?;
        tx.execute(
            &format!("DELETE FROM commits WHERE entity IN {OLD}"),
            [cutoff],
        )?;
        let nodes = tx.execute("DELETE FROM nodes WHERE recorded_at < ?1", [cutoff])?;
        let report = PruneReport {
            nodes: nodes as u64,
            edges: edges as u64,
            older_than,
        };
        if nodes > 0 {
            add_meta(&tx, "prune_nodes", nodes as i64)?;
            add_meta(&tx, "prune_edges", edges as i64)?;
            tx.execute(
                "INSERT INTO meta VALUES ('prune_before', ?1)
                 ON CONFLICT (key) DO UPDATE SET value = max(value, ?1)",
                [cutoff],
            )?;
        }
        tx.commit()?;
        Ok(report)
    }

    /// Counts of the activities last seen at or after `since`, or all of them.
    pub fn summary(&self, since: Option<SystemTime>) -> Result<Summary> {
        let from = since.map_or(0, millis);
        let mut outcomes = self.conn.prepare_cached(
            "SELECT coalesce(outcome, 'unknown'), count(*) FROM nodes
             WHERE kind & ?1 != 0 AND declared = 1 AND recorded_at >= ?2
             GROUP BY 1 ORDER BY 2 DESC, 1",
        )?;
        let outcomes: Vec<(String, u64)> = outcomes
            .query_map(params![ACTIVITY, from], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut rules = self.conn.prepare_cached(
            "SELECT substr(e.dst, 15), count(DISTINCT e.src) FROM edges e
             JOIN nodes n ON n.id = e.src
             WHERE substr(e.dst, 1, 14) = 'urn:mcli:rule:' AND n.recorded_at >= ?1
             GROUP BY e.dst ORDER BY 2 DESC, 1 LIMIT ?2",
        )?;
        let rules = rules
            .query_map(params![from, SUMMARY_RULES as i64], |r| {
                Ok((r.get(0)?, r.get::<_, i64>(1)?.unsigned_abs()))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Summary {
            activities: outcomes.iter().map(|(_, n)| n).sum(),
            outcomes,
            rules,
        })
    }

    /// The paths an entity had, for local output only.
    pub fn paths_of(&self, entity: &str) -> Result<Vec<String>> {
        let mut query = self
            .conn
            .prepare_cached("SELECT path FROM paths WHERE entity = ?1 ORDER BY path")?;
        let paths = query.query_map([entity], |r| r.get(0))?;
        Ok(paths.collect::<rusqlite::Result<_>>()?)
    }
}
