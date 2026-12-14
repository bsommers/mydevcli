//! The queue of sealed envelopes and the running totals, in SQLite.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mcli_contracts::{EventType, TelemetryEnvelope};
use mcli_core::{ErrorCode, McliError, McliHome};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::keys::Keys;

pub const DEFAULT_CAP_BYTES: u64 = 50 * 1024 * 1024;
/// Charged per row on top of its bytes, for what SQLite adds.
const ROW_OVERHEAD: u64 = 64;
/// Upper bounds of the latency histogram, in milliseconds.
pub(crate) const BOUNDS: [f64; 12] = [
    0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 7.5, 10.0, 20.0, 50.0, 100.0, 500.0,
];

pub(crate) fn key_path(home: &McliHome) -> PathBuf {
    crate::config::dir(home).join("key")
}

#[derive(Debug, Clone)]
pub struct Stats {
    /// Cumulative totals; they outlive the queue.
    pub counters: BTreeMap<String, u64>,
    pub queue_depth: u64,
}

impl Stats {
    pub(crate) fn count(&self, name: &str) -> u64 {
        self.counters.get(name).copied().unwrap_or(0)
    }

    /// Hook latencies per histogram bucket, the last one unbounded.
    pub(crate) fn buckets(&self) -> Vec<u64> {
        (0..=BOUNDS.len())
            .map(|i| self.count(&format!("latency_bucket_{i}")))
            .collect()
    }

    /// The upper bound of the bucket holding the `p`th percentile, in ms.
    pub fn latency_ms(&self, p: f64) -> Option<f64> {
        let buckets = self.buckets();
        let total: u64 = buckets.iter().sum();
        let rank = (total as f64 * p / 100.0).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (i, n) in buckets.iter().enumerate() {
            seen += n;
            if total > 0 && seen >= rank {
                return Some(BOUNDS.get(i).copied().unwrap_or(f64::INFINITY));
            }
        }
        None
    }
}

#[derive(Debug)]
pub(crate) enum WalError {
    Sql(rusqlite::Error),
    Io(std::io::Error),
}

impl From<rusqlite::Error> for WalError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}

impl WalError {
    pub(crate) fn is_corrupt(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        matches!(self, Self::Sql(rusqlite::Error::SqliteFailure(e, _))
            if matches!(e.code, DatabaseCorrupt | NotADatabase))
    }
}

impl std::fmt::Display for WalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sql(e) => e.fmt(f),
            Self::Io(e) => e.fmt(f),
        }
    }
}

pub(crate) struct Wal {
    conn: Connection,
}

fn add(conn: &Connection, name: &str, n: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO counters (name, value) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET value = value + ?2",
    )?
    .execute(params![name, n])?;
    Ok(())
}

impl Wal {
    /// Create or open the store. `max_pages` caps the file, as a full disk would.
    pub(crate) fn open(path: &Path, max_pages: Option<u32>) -> Result<Self, WalError> {
        // Created private before SQLite sees it; its side files copy the mode.
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)
            .map_err(WalError::Io)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(WalError::Io)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        conn.execute_batch(
            "PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS events (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, size INTEGER NOT NULL, body BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS counters (
                 name TEXT PRIMARY KEY, value INTEGER NOT NULL);",
        )?;
        let health: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if health != "ok" {
            return Err(WalError::Sql(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                None,
            )));
        }
        if let Some(pages) = max_pages {
            conn.query_row(&format!("PRAGMA max_page_count={pages}"), [], |_| Ok(()))?;
        }
        Ok(Self { conn })
    }

    /// An existing store only, so reading never creates state.
    fn open_existing(path: &Path) -> Result<Option<Self>, WalError> {
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        // A store this new has no tables yet.
        let ready: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE name = 'counters'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(ready.map(|_| Self { conn }))
    }

    /// Queue an event, count it, and drop the oldest to stay under `cap`.
    pub(crate) fn append(
        &mut self,
        envelope: &TelemetryEnvelope,
        keys: &Keys,
        cap: u64,
    ) -> Result<(), WalError> {
        let plain = serde_json::to_vec(envelope).map_err(|e| WalError::Io(e.into()))?;
        let body = keys.seal(&plain);
        let size = body.len() as u64 + ROW_OVERHEAD;
        let tx = self.conn.transaction()?;
        tx.prepare_cached("INSERT INTO events (size, body) VALUES (?1, ?2)")?
            .execute(params![size as i64, body])?;
        add(&tx, "queued_bytes", size as i64)?;
        add(&tx, "events_total", 1)?;
        if let Some(m) = &envelope.metrics {
            if envelope.event_type == EventType::HookEvaluated {
                let decision = format!("{:?}", m.decision).to_lowercase();
                let mode = format!("{:?}", m.mode).to_lowercase();
                let bucket = BOUNDS
                    .iter()
                    .position(|b| m.latency_ms <= *b)
                    .unwrap_or(BOUNDS.len());
                add(&tx, "hook_evaluations_total", 1)?;
                add(&tx, &format!("decision_{decision}"), 1)?;
                add(&tx, &format!("mode_{mode}"), 1)?;
                add(&tx, &format!("latency_bucket_{bucket}"), 1)?;
                add(&tx, "latency_sum_us", (m.latency_ms * 1000.0) as i64)?;
            }
        }
        let mut queued: i64 = tx.query_row(
            "SELECT value FROM counters WHERE name = 'queued_bytes'",
            [],
            |r| r.get(0),
        )?;
        while queued > cap as i64 {
            let oldest: Option<i64> = tx
                .prepare_cached(
                    "DELETE FROM events WHERE seq = (SELECT MIN(seq) FROM events) RETURNING size",
                )?
                .query_row([], |r| r.get(0))
                .optional()?;
            let Some(size) = oldest else { break };
            queued -= size;
            add(&tx, "queued_bytes", -size)?;
            add(&tx, "dropped_events_total", 1)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Up to `limit` rows after `seq`, oldest first; `None` cannot be read.
    pub(crate) fn rows(
        &self,
        after: i64,
        limit: usize,
        keys: &Keys,
    ) -> Result<Vec<(i64, Option<TelemetryEnvelope>)>, WalError> {
        let mut query = self
            .conn
            .prepare("SELECT seq, body FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2")?;
        let rows = query.query_map(params![after, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        rows.map(|row| {
            let (seq, body) = row?;
            let envelope = keys
                .open(&body)
                .and_then(|plain| serde_json::from_slice(&plain).ok());
            Ok((seq, envelope))
        })
        .collect()
    }

    /// Remove rows up to `seq`, adding `n` of them to `counter`.
    pub(crate) fn remove_through(&mut self, seq: i64, counter: &str) -> Result<(), WalError> {
        let tx = self.conn.transaction()?;
        let (n, size): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM events WHERE seq <= ?1",
            [seq],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        tx.execute("DELETE FROM events WHERE seq <= ?1", [seq])?;
        add(&tx, "queued_bytes", -size)?;
        add(&tx, counter, n)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn add(&self, name: &str, n: u64) -> Result<(), WalError> {
        Ok(add(&self.conn, name, n as i64)?)
    }

    pub(crate) fn stats(&self) -> Result<Stats, WalError> {
        let mut query = self.conn.prepare("SELECT name, value FROM counters")?;
        let mut counters = query
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        for name in [
            "events_total",
            "exported_total",
            "dropped_events_total",
            "rejected_events_total",
            "export_failures_total",
        ] {
            counters.entry(name.into()).or_insert(0);
        }
        counters.remove("queued_bytes");
        let queue_depth: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
        Ok(Stats {
            counters,
            queue_depth: queue_depth as u64,
        })
    }
}

fn unreadable(e: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, format!("telemetry store: {e}"))
}

fn reader(home: &McliHome) -> Result<Option<(Wal, Keys)>, McliError> {
    let Some(wal) = Wal::open_existing(&home.wal_db()).map_err(unreadable)? else {
        return Ok(None);
    };
    Ok(Keys::load(&key_path(home))?.map(|keys| (wal, keys)))
}

/// Events queued after `seq`, oldest first, with their sequence numbers.
pub fn after(
    home: &McliHome,
    seq: i64,
    limit: usize,
) -> Result<Vec<(i64, TelemetryEnvelope)>, McliError> {
    let Some((wal, keys)) = reader(home)? else {
        return Ok(Vec::new());
    };
    let rows = wal.rows(seq, limit, &keys).map_err(unreadable)?;
    Ok(rows
        .into_iter()
        .filter_map(|(s, e)| Some((s, e?)))
        .collect())
}

/// The sequence number of the newest queued event, or 0.
pub fn last_seq(home: &McliHome) -> Result<i64, McliError> {
    let Some(wal) = Wal::open_existing(&home.wal_db()).map_err(unreadable)? else {
        return Ok(0);
    };
    wal.conn
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))
        .map_err(unreadable)
}

/// The newest `last` queued events, oldest first: what an export would send.
pub fn pending(home: &McliHome, last: usize) -> Result<Vec<TelemetryEnvelope>, McliError> {
    let Some((wal, _)) = reader(home)? else {
        return Ok(Vec::new());
    };
    let start: i64 = wal
        .conn
        .query_row(
            "SELECT COALESCE(MIN(seq), 1) - 1 FROM
                 (SELECT seq FROM events ORDER BY seq DESC LIMIT ?1)",
            [last.min(i64::MAX as usize) as i64],
            |r| r.get(0),
        )
        .map_err(unreadable)?;
    Ok(after(home, start, last)?
        .into_iter()
        .map(|(_, e)| e)
        .collect())
}

pub fn stats(home: &McliHome) -> Result<Stats, McliError> {
    match Wal::open_existing(&home.wal_db()).map_err(unreadable)? {
        Some(wal) => wal.stats().map_err(unreadable),
        None => Ok(Stats {
            counters: BTreeMap::new(),
            queue_depth: 0,
        }),
    }
}
