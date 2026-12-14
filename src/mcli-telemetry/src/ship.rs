//! Send what is queued, oldest first. Rows go only after the receiver has
//! taken them, so a crash in between resends them with the same `event_id`.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use mcli_contracts::TelemetryEnvelope;
use mcli_core::McliHome;

use crate::keys::{random_fraction, Keys};
use crate::wal::{self, Wal};
use crate::{Config, ExportError, Exporter, OtlpExporter};

const BATCH: usize = 256;
const MAX_BACKOFF_SECS: u64 = 600;

/// Keeps the export thread going. It is not joined: a send in flight must not
/// delay the daemon's stop, and whatever is unacknowledged stays queued.
pub struct Shipping(#[allow(dead_code)] mpsc::Sender<()>);

pub struct Shipper {
    home: McliHome,
    failures: u32,
}

fn unavailable(e: impl std::fmt::Display) -> ExportError {
    ExportError::Unavailable(e.to_string())
}

impl Shipper {
    pub fn new(home: &McliHome) -> Self {
        Self {
            home: home.clone(),
            failures: 0,
        }
    }

    /// One flush to the configured endpoint; nothing at all without one.
    /// Returns the number of events sent.
    pub fn tick(&mut self) -> Result<usize, ExportError> {
        let Some(endpoint) = Config::load(&self.home)
            .and_then(|c| c.endpoint())
            .map_err(unavailable)?
        else {
            self.failures = 0;
            return Ok(0);
        };
        self.ship(&OtlpExporter::new(&endpoint))
    }

    /// Flush every so often on a thread of its own, until the handle is dropped.
    pub fn spawn(home: &McliHome) -> Shipping {
        let (stop, stopped) = mpsc::channel::<()>();
        let mut shipper = Self::new(home);
        let spawned = thread::Builder::new()
            .name("mcli-export".into())
            .spawn(move || {
                while stopped.recv_timeout(shipper.next_delay()) == Err(RecvTimeoutError::Timeout) {
                    if let Err(e) = shipper.tick() {
                        tracing::debug!(?e, "export failed; will retry");
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no telemetry export");
        }
        Shipping(stop)
    }

    /// Drain the queue through `exporter`.
    pub fn ship(&mut self, exporter: &dyn Exporter) -> Result<usize, ExportError> {
        let store = self.home.wal_db();
        if !store.exists() {
            return Ok(0);
        }
        let Some(keys) = Keys::load(&wal::key_path(&self.home)).map_err(unavailable)? else {
            return Ok(0);
        };
        // Corruption is left to the writer, which owns the file.
        let mut wal = Wal::open(&store, None).map_err(unavailable)?;
        wal.add("heartbeats_total", 1).map_err(unavailable)?;
        wal.add("export_attempts_total", 1).map_err(unavailable)?;
        let sent = self.drain(&mut wal, &keys, exporter);
        match &sent {
            Ok(_) => self.failures = 0,
            Err(_) => {
                self.failures = self.failures.saturating_add(1);
                wal.add("export_failures_total", 1).map_err(unavailable)?;
            }
        }
        if let Ok(stats) = wal.stats() {
            if sent.is_ok() {
                if let Err(e) = exporter.export_metrics(&stats) {
                    tracing::debug!(?e, "metrics not sent");
                }
            }
        }
        sent
    }

    fn drain(
        &self,
        wal: &mut Wal,
        keys: &Keys,
        exporter: &dyn Exporter,
    ) -> Result<usize, ExportError> {
        let mut sent = 0;
        loop {
            let rows = wal.rows(0, BATCH, keys).map_err(unavailable)?;
            let Some(&(last, _)) = rows.last() else {
                return Ok(sent);
            };
            let batch: Vec<TelemetryEnvelope> = rows.into_iter().filter_map(|r| r.1).collect();
            // Sealed under a key that is gone: they can never be sent.
            let outcome = if batch.is_empty() {
                "dropped_events_total"
            } else {
                match exporter.export(&batch) {
                    Ok(()) => {
                        sent += batch.len();
                        "exported_total"
                    }
                    Err(ExportError::Rejected(why)) => {
                        tracing::warn!(%why, "the receiver rejected a batch; dropping it");
                        "rejected_events_total"
                    }
                    Err(e) => return Err(e),
                }
            };
            wal.remove_through(last, outcome).map_err(unavailable)?;
        }
    }

    /// Until the next flush: jittered, and doubling while the receiver is away.
    pub fn next_delay(&self) -> Duration {
        let [low, high] = Config::load(&self.home).unwrap_or_default().flush_secs;
        let low = low.clamp(1, MAX_BACKOFF_SECS);
        let high = high.clamp(low, MAX_BACKOFF_SECS);
        let jitter = random_fraction();
        let secs = if self.failures == 0 {
            low as f64 + jitter * (high - low) as f64
        } else {
            let doubled = low.saturating_mul(1 << self.failures.min(20));
            doubled.min(MAX_BACKOFF_SECS) as f64 * (0.85 + 0.15 * jitter)
        };
        Duration::from_secs_f64(secs)
    }
}
