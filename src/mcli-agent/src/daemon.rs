//! Run the daemon in this process until SIGTERM or SIGINT.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mcli_core::{ErrorCode, McliError, McliHome};
use mcli_domain::host::{EvaluatorHost, HostLimits};
use mcli_domain::policy::PolicySnapshot;
use mcli_telemetry::{EventSink, Options, Recorder, Shipper};
use tokio::signal::unix::{signal, SignalKind};

use crate::auth::SystemPeer;
use crate::lifecycle::Instance;
use crate::lineage::{Feed, DEFAULT_RETENTION_DAYS};
use crate::org::OrgSource;
use crate::server::{noted_org, serve_daemon, ServerConfig, MAX_BODY};
use crate::settings::Settings;

/// How soon a `mcli sync` takes effect.
const RELOAD_EVERY: Duration = Duration::from_secs(5);

/// Well above the server's connection limit.
const FD_LIMIT: u64 = 2048;

/// macOS starts processes with 256 descriptors, too few for a full server.
/// Best effort: a low hard limit stays.
pub fn raise_fd_limit() {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};

    let limit = getrlimit(Resource::Nofile);
    let wanted = limit.maximum.map_or(FD_LIMIT, |max| max.min(FD_LIMIT));
    if limit.current.is_some_and(|current| current < wanted) {
        let raised = Rlimit {
            current: Some(wanted),
            maximum: limit.maximum,
        };
        if let Err(e) = setrlimit(Resource::Nofile, raised) {
            tracing::warn!(error = %e, "could not raise the descriptor limit");
        }
    }
}

/// The default hook prints the panic message, which may quote a request.
fn log_panics() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("unnamed");
        let location = info.location().map(ToString::to_string).unwrap_or_default();
        tracing::error!(thread, %location, "panic");
    }));
}

/// Picks up what `mcli sync` activated, and lets packs go stale or expire.
fn reload(
    settings: Arc<Settings>,
    feed: Arc<Feed>,
    sink: Arc<dyn EventSink>,
    mut org: OrgSource,
    mut clean: bool,
) {
    let spawned = std::thread::Builder::new()
        .name("mcli-reload".into())
        .spawn(move || loop {
            std::thread::sleep(RELOAD_EVERY);
            settings.poll();
            feed.set_retention(settings.retention_days());
            let now = SystemTime::now();
            for graph in org.refresh(&settings, now, &mut clean) {
                feed.graph(graph);
            }
            noted_org(&settings, Some(sink.as_ref()));
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "rules will not reload until the daemon restarts");
    }
}

/// `Ok(false)` when another daemon already serves this home.
pub fn run(home: &McliHome) -> Result<bool, McliError> {
    home.ensure()?;
    let Some(instance) = Instance::acquire(home)? else {
        return Ok(false);
    };
    log_panics();
    raise_fd_limit();
    crate::fallback::write_default(home)?;
    let io = |e: std::io::Error| McliError::new(ErrorCode::Io, format!("daemon: {e}"));
    let runtime = tokio::runtime::Runtime::new().map_err(io)?;
    runtime.block_on(async {
        // Installed before the socket exists, so a stop can never be missed.
        let mut term = signal(SignalKind::terminate()).map_err(io)?;
        let mut interrupt = signal(SignalKind::interrupt()).map_err(io)?;
        let listener = instance.listen()?;
        // Both run on their own threads and cannot stop the daemon from serving.
        let feed = Feed::start(home, DEFAULT_RETENTION_DAYS);
        let recorder = Arc::new(Recorder::start(
            home,
            Options {
                tap: Some(feed.clone()),
                ..Options::default()
            },
        ));
        let _shipping = Shipper::spawn(home);
        let host = Arc::new(EvaluatorHost::new(
            mcli_engine::evaluators(),
            Arc::new(PolicySnapshot::default()),
            HostLimits::default(),
        ));
        let settings = Arc::new(Settings::new(Arc::clone(&host), Some(home)));
        // Loaded and compiled before serving, so no hook sees an empty rule set.
        let mut clean = false;
        let mut org = OrgSource::system(home);
        let now = SystemTime::now();
        for graph in org.refresh(&settings, now, &mut clean) {
            feed.graph(graph);
        }
        noted_org(&settings, Some(recorder.as_ref()));
        settings.poll();
        feed.set_retention(settings.retention_days());
        reload(
            Arc::clone(&settings),
            Arc::clone(&feed),
            recorder.clone(),
            org,
            clean,
        );
        let config = ServerConfig {
            peers: Arc::new(SystemPeer),
            uid: rustix::process::geteuid().as_raw(),
            host,
            max_body: MAX_BODY,
        };
        let deadline = HostLimits::default().deadline;
        let sink = Some(recorder.clone() as Arc<dyn mcli_telemetry::EventSink>);
        let served = serve_daemon(
            listener,
            config,
            deadline,
            sink,
            Some(settings),
            Some(home.clone()),
            async move {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = interrupt.recv() => {}
                }
            },
        )
        .await;
        recorder.drain();
        feed.drain_briefly();
        served
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::{span, Event, Metadata, Subscriber};

    /// Collects every event field as text.
    struct Capture(Arc<Mutex<String>>);

    impl Visit for Capture {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            *self.0.lock().unwrap() += &format!("{field}={value:?};");
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &Event<'_>) {
            event.record(&mut Capture(Arc::clone(&self.0)));
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    #[test]
    fn a_panic_is_logged_without_its_message() {
        let log = Arc::new(Mutex::new(String::new()));
        let previous = std::panic::take_hook();
        super::log_panics();
        let worker = std::thread::Builder::new().name("mcli-eval".into()).spawn({
            let log = Arc::clone(&log);
            move || {
                tracing::subscriber::with_default(Capture(log), || {
                    let _ = std::panic::catch_unwind(|| panic!("s3cret-content"));
                });
            }
        });
        let joined = worker.unwrap().join();
        std::panic::set_hook(previous);
        joined.unwrap();

        let log = log.lock().unwrap();
        assert!(log.contains("mcli-eval"), "{log}");
        assert!(log.contains("daemon.rs:"), "{log}");
        assert!(!log.contains("s3cret"), "{log}");
    }
}
