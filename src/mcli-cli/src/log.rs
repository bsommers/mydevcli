//! Structured logs on stderr, so stdout stays machine-readable.

use mcli_core::Env;
use tracing_subscriber::EnvFilter;

/// The daemon records each evaluation; other commands stay quiet.
const DEFAULT_FILTER: &str = "warn,mcli_agent::requests=info";

/// Install the process-wide subscriber, filtered by `MCLI_LOG`.
pub fn init(env: &dyn Env) {
    let filter = env
        .var("MCLI_LOG")
        .and_then(|v| EnvFilter::try_new(v.to_str()?).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT_FILTER));
    // Fails only if a subscriber is already set, which keeps the first one.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}
