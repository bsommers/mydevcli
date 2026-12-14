//! Local-first telemetry (plan 05): every event is scrubbed, sealed and queued
//! on this machine; export over OTLP happens only if an endpoint is configured.

mod config;
mod keys;
mod otlp;
mod recorder;
mod scrub;
mod ship;
mod wal;

use mcli_contracts::{HealthReport, TelemetryEnvelope};

pub use config::Config;
pub use keys::Keys;
pub use otlp::OtlpExporter;
pub use recorder::{Options, Recorder};
pub use scrub::{scrub, RawEvent};
pub use ship::{Shipper, Shipping};
pub use wal::{after, last_seq, pending, stats, Stats, DEFAULT_CAP_BYTES};

/// SHA-256, for [`RawEvent::content_digests`].
pub fn digest(data: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

/// Where events go.
pub trait EventSink: Send + Sync {
    /// Never blocks and never fails the caller.
    fn emit(&self, event: RawEvent);
    /// Events are being lost, so responses must say so (G6).
    fn losing(&self) -> bool;
    fn health(&self) -> HealthReport;
}

#[derive(Debug)]
pub enum ExportError {
    /// Worth retrying.
    Unavailable(String),
    /// The receiver calls the data invalid; sending it again cannot help.
    Rejected(String),
}

pub trait Exporter {
    fn export(&self, batch: &[TelemetryEnvelope]) -> Result<(), ExportError>;
    /// Best effort: totals are cumulative, so the next call makes up a miss.
    fn export_metrics(&self, _stats: &Stats) -> Result<(), ExportError> {
        Ok(())
    }
}
