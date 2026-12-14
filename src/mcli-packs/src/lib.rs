//! Signed packs, composition and the lock (plan 07).
//!
//! Nothing here runs on the hook path. [`Store::load`] reads only local files
//! (G1); [`Store::sync`] is the one place that may reach a source. Trust roots
//! and pack sources come from [`SourcesConfig`], which callers load from user or
//! org configuration, never from the repository being checked.

mod bundle;
mod compose;
mod config;
mod files;
mod prov;
mod sign;
mod source;
mod store;
mod workspace;

pub use bundle::{build, build_at, bundle_file_name, BuildError, Bundle, MAX_BUNDLE_BYTES};
pub use compose::{compose, Conflict, ConflictKind};
pub use config::{ConfigError, SourceSpec, SourcesConfig, TrustEntry, TrustRoot};
pub use mcli_contracts::Pin;
pub use sign::{
    Ed25519Verifier, KeyError, SignError, Signer, SigningKey, VerifiedPack, Verifier, VerifyError,
};
pub use source::{open_source, PackRef, PackSource, SourceError};
pub use store::{
    Active, FailureKind, LoadError, LoadOptions, PackChange, PackFailure, Store, SyncError,
    SyncOptions, SyncReport, Update,
};
pub use workspace::{detect_workspace, init_stack, InitError, Workspace};
