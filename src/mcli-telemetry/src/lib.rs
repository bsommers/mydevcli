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
use mcli_core::{McliError, McliHome};
use sha1::{Digest, Sha1};

pub use config::Config;
pub use keys::Keys;
pub use otlp::OtlpExporter;
pub use recorder::{Options, Recorder};
pub use scrub::{scrub, FileRef, RawEvent};
pub use ship::{Shipper, Shipping};
pub use wal::{after, last_seq, pending, stats, Stats, DEFAULT_CAP_BYTES};

/// The git blob id of `content`, in git's default SHA-1 object format. It is
/// the identity of a file version (plan 13).
pub fn blob_id(content: &[u8]) -> String {
    // SHA-1 because git names content with it; nothing is secured by it.
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", content.len()).as_bytes());
    hash.update(content);
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The key that file ids are made with, if this machine has recorded anything.
pub fn local_keys(home: &McliHome) -> Result<Option<Keys>, McliError> {
    Keys::load(&wal::key_path(home))
}

/// What of an event stays on this machine, by entity id.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LocalFacts {
    /// Entity and the path it had.
    pub paths: Vec<(String, String)>,
    /// Entity and the commit that holds it.
    pub commits: Vec<(String, String)>,
}

/// Takes each envelope as it is scrubbed, for the lineage store (plan 13).
/// Neither call may block: [`Tap::lost`] is made on the hook path.
pub trait Tap: Send + Sync {
    fn record(&self, envelope: &TelemetryEnvelope, local: LocalFacts);
    /// Events that never got as far as an envelope.
    fn lost(&self, n: u64);
    /// Records are being lost.
    fn losing(&self) -> bool;
    fn health(&self) -> HealthReport;
}

/// Where events go.
pub trait EventSink: Send + Sync {
    /// Never blocks and never fails the caller.
    fn emit(&self, event: RawEvent);
    /// Events are being lost, so responses must say so (G6).
    fn losing(&self) -> bool;
    fn health(&self) -> HealthReport;
    /// Lineage records are being lost.
    fn lineage_losing(&self) -> bool {
        false
    }
    /// Every component behind this sink.
    fn reports(&self) -> Vec<HealthReport> {
        vec![self.health()]
    }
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
