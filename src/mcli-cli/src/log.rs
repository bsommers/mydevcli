//! Structured logs on stderr, so stdout stays machine-readable.

use mcli_core::Env;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

/// The daemon records each evaluation; other commands stay quiet.
const DEFAULT_FILTER: &str = "warn,mcli_agent::requests=info";

/// Install the process-wide subscriber, filtered by `MCLI_LOG`.
pub fn init(env: &dyn Env) {
    let filter = env
        .var("MCLI_LOG")
        .and_then(|v| EnvFilter::try_new(v.to_str()?).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT_FILTER));
    // The MCP library logs whole messages, tool arguments included, so it is
    // silenced whatever the filter says (G5).
    let quiet = filter_fn(|meta| !meta.target().starts_with("rmcp"));
    // Fails only if a subscriber is already set, which keeps the first one.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .finish()
        .with(quiet)
        .try_init();
}
