//! The daemon's side of the organisation document (ADR 0008).
#[path = "../support/packs.rs"]
mod support;

#[path = "../support/org.rs"]
mod org;

#[path = "../support/agent_org.rs"]
mod daemon;

use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use daemon::*;
use mcli_agent::server::{serve_daemon, ServerConfig, MAX_BODY};
use mcli_agent::{auth::SystemPeer, client, settings::Change};
use mcli_contracts::{
    decode, EventType, HealthReport, HealthStatus, Kind, OrgState, TelemetryEnvelope,
};
use mcli_core::Mode;
use mcli_domain::host::HostLimits;
use mcli_domain::policy::RulePolicy;
use mcli_telemetry::{scrub, EventSink, Keys, RawEvent};
use serde_json::json;
use support::{pack, write_private, Spec};

#[test]
fn without_a_system_file_there_is_no_organisation_layer() {
    let org = Org::without_system_file();
    let daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::None);
    assert_eq!(daemon.mode(), Mode::Enforce);
    assert!(!daemon.settings.org_degraded());
    assert!(daemon.status().is_null());
    assert!(daemon.settings.take_org_changes().is_empty());
}

#[test]
fn a_verified_bundle_loosens_and_only_it_may() {
    let org = Org::new();
    org.release("1.0.0", &document(7, "warn"));
    let daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
    assert_eq!(daemon.servers(), ["org/s7"]);
    assert_eq!(daemon.mode(), Mode::Warn);
    assert!(!daemon.settings.org_degraded());

    let effective = daemon.settings.effective(None);
    assert_eq!(effective["rules"]["r/one"]["set_by"]["mode"], "org");
    assert_eq!(effective["org"]["bundle"]["sequence"], 7);
    assert_eq!(effective["org"]["bundle"]["signer"], "admin@test");

    // Local still only tightens, judged against the organisation's value.
    let refused = daemon.settings.edit("rules.r/one.mode", Some(json!("off")));
    assert!(refused.is_err(), "{refused:?}");
    daemon
        .settings
        .edit("rules.r/one.mode", Some(json!("enforce")))
        .unwrap();
    assert_eq!(daemon.mode(), Mode::Enforce);
    daemon.settings.edit("rules.r/one.mode", None).unwrap();
    assert_eq!(daemon.mode(), Mode::Warn);
}

// 08-TC-12
#[test]
fn an_older_sequence_is_refused_across_a_restart() {
    let org = Org::new();
    org.release("1.0.0", &document(5, "warn"));
    let mut daemon = Daemon::start(&org);
    org.release("1.0.1", &document(4, "off"));
    daemon.reload(&org);
    for daemon in [&daemon, &Daemon::start(&org)] {
        assert_eq!(daemon.state(), OrgState::Strict);
        assert!(daemon.servers().is_empty());
        assert_eq!(daemon.mode(), Mode::Enforce);
        assert!(daemon.settings.org_degraded());
        let status = daemon.status();
        assert!(status["error"].as_str().unwrap().contains("sequence"));
        assert_eq!(status["require_packs"][0]["name"], "org/sec");
    }
    // An equal or higher one is taken.
    org.release("1.0.2", &document(5, "warn"));
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
}

// 08-TC-12
#[test]
fn a_version_below_the_minimum_is_refused() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::Ok);
    org.system_file("  min_version: 2.0.0\n");
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::Strict);
    assert_eq!(daemon.mode(), Mode::Enforce);
}

// 08-TC-12
#[test]
fn a_bundle_stops_at_its_expiry_without_a_reload() {
    let org = Org::new();
    let lasts = Duration::from_secs(3);
    org.put("1.0.0", &org.bundle("1.0.0", &document(1, "warn"), lasts));
    assert!(org.sync().failure.is_none());
    let mut daemon = Daemon::start(&org);
    assert_eq!(daemon.mode(), Mode::Warn);
    thread::sleep(lasts + Duration::from_millis(100));
    // What a hook request does first.
    daemon.settings.poll();
    assert_eq!(daemon.mode(), Mode::Enforce);
    assert_eq!(daemon.state(), OrgState::Strict);
    assert_eq!(daemon.status()["require_packs"][0]["name"], "org/sec");
    assert!(daemon.status()["missing_packs"][0].is_null());
    let changes = daemon.settings.take_org_changes();
    let last = changes.last().unwrap();
    assert_eq!(last.change, Change::Rejected);
    let bundle = last.bundle.as_ref().expect("names the expired bundle");
    assert_eq!((bundle.sequence, &*bundle.signer), (Some(1), "admin@test"));
    // The reload says the same, and records nothing twice.
    daemon.reload(&org);
    assert!(daemon.settings.take_org_changes().is_empty());
}

#[test]
fn an_unusable_system_file_is_strict_and_keeps_the_required_packs() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    chmod_system(&org, 0o666);
    for daemon in [
        {
            daemon.reload(&org);
            &daemon
        },
        &Daemon::start(&org),
    ] {
        assert_eq!(daemon.state(), OrgState::Strict);
        assert_eq!(daemon.mode(), Mode::Enforce);
        assert!(daemon.settings.org_degraded());
        assert_eq!(daemon.status()["require_packs"][0]["name"], "org/sec");
        // No system key can be read, so nothing vouches for the pack.
        assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
    }
}

fn chmod_system(at: &Org, mode: u32) {
    org::chmod(&at.w.path(org::FILE), mode);
}

#[test]
fn a_required_pack_that_is_missing_or_older_is_degraded() {
    let org = Org::new();
    let newer = document(1, "warn").replace("min_version: 1.0.0", "min_version: 1.2.0");
    org.release("1.0.0", &newer);
    let mut daemon = Daemon::start(&org);
    assert_eq!(daemon.state(), OrgState::Ok, "approvals are unaffected");
    assert!(daemon.settings.org_degraded());
    assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
    org.install_pack("1.2.0");
    daemon.reload(&org);
    assert!(!daemon.settings.org_degraded());
}

// G3
#[test]
fn a_self_signed_substitute_does_not_meet_a_required_pack() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    assert!(!daemon.settings.org_degraded());

    org.substitute_pack("1.9.0");
    daemon.reload(&org);
    let restarted = Daemon::start(&org);
    for daemon in [&daemon, &restarted] {
        // It is installed and trusted by the user, and still does not count.
        assert!(daemon.settings.base().rules.contains_key("r/one"));
        assert_eq!(daemon.state(), OrgState::Ok);
        assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
        assert!(daemon.settings.org_degraded());
    }

    // Nor in the strict state.
    std::fs::remove_file(org.org_blob(&daemon)).unwrap();
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::Strict);
    assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
}

// G3
#[test]
fn a_system_key_alone_does_not_make_a_pack_trusted() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    write_private(&org.home.root().join("mcli-sources.yaml"), "trust: []\n");
    let daemon = Daemon::start(&org);
    assert!(!daemon.settings.base().rules.contains_key("r/one"));
    assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
}

// `required: false` lets a machine go without a bundle it never had, not lose one.
#[test]
fn removing_an_accepted_optional_bundle_is_the_strict_state() {
    let org = Org::new();
    org.optional();
    let mut fresh = Daemon::start(&org);
    assert_eq!(fresh.state(), OrgState::None, "never synced");
    org.release("1.0.0", &document(1, "warn"));
    fresh.reload(&org);
    assert_eq!(fresh.state(), OrgState::Ok);
    fresh.settings.take_org_changes();

    org.tamper("packs/state.json", |state| {
        state.as_object_mut().unwrap().remove("org");
    });
    fresh.reload(&org);
    let changes = fresh.settings.take_org_changes();
    assert_eq!(changes.last().unwrap().change, Change::Rejected);
    for daemon in [&fresh, &Daemon::start(&org)] {
        assert_eq!(daemon.state(), OrgState::Strict);
        assert_eq!(daemon.mode(), Mode::Enforce);
        assert!(daemon.servers().is_empty());
        assert!(daemon.settings.org_degraded());
        assert_eq!(daemon.status()["require_packs"][0]["name"], "org/sec");
    }
}

#[test]
fn dropping_the_organisation_layer_is_an_event() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    daemon.settings.take_org_changes();
    std::fs::remove_file(org.w.path(org::FILE)).unwrap();
    daemon.reload(&org);
    assert_eq!(daemon.state(), OrgState::None);
    let changes = daemon.settings.take_org_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].change, Change::Rejected);
    assert_eq!(changes[0].bundle.as_ref().unwrap().signer, "admin@test");
    daemon.reload(&org);
    assert!(daemon.settings.take_org_changes().is_empty(), "once");
}

// G3: the record is the user's to edit, the signed bundle is not.
#[test]
fn an_emptied_record_removes_no_requirement() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    // Nothing verifies as in force, whatever the reason.
    org.system_file("  min_version: 2.0.0\n");
    let strict = |daemon: &Daemon| {
        assert_eq!(daemon.state(), OrgState::Strict);
        assert_eq!(daemon.status()["require_packs"][0]["name"], "org/sec");
        assert!(daemon.status()["require_packs"][1].is_null());
    };
    org.tamper("org-state.json", |record| {
        record["require_packs"] = json!([]);
    });
    strict(&Daemon::start(&org));
    // Nor with the whole record emptied, while the bundle is installed.
    org.tamper("org-state.json", |record| *record = json!({}));
    strict(&Daemon::start(&org));
    daemon.reload(&org);
    strict(&daemon);
}

// G3
#[test]
fn an_expired_pack_meets_no_requirement_and_keeps_its_precedence() {
    let org = Org::new();
    org.release("1.0.0", &requiring_only());
    let lasts = Duration::from_secs(3);
    let rival = [("r/one", "off", LOOSE)];
    org.install_expiring_rival(
        &pack("org/sec", "1.1.0", "platform"),
        Some(lasts),
        &with(pack("own/rival", "1.0.0", "security"), &rival),
    );
    let mut daemon = Daemon::start(&org);
    assert!(!daemon.settings.org_degraded());
    thread::sleep(lasts + Duration::from_millis(100));
    daemon.reload(&org);
    for daemon in [&daemon, &Daemon::start(&org)] {
        assert_eq!(daemon.status()["missing_packs"][0], "org/sec");
        assert!(daemon.settings.org_degraded());
        assert_eq!(body(&daemon.rule()), "; org/sec 1.1.0\n");
        assert_eq!(daemon.mode(), Mode::Enforce);
    }
}

/// `document` without a rule of its own, so only the packs decide `r/one`.
fn requiring_only() -> String {
    document(1, "warn").replace("rules:\n  r/one: {mode: warn}\n", "")
}

fn with<'a>(mut spec: Spec<'a>, rules: &'a [(&'a str, &'a str, &'a str)]) -> Spec<'a> {
    spec.rules = rules;
    spec
}

const LOOSE: &str = "bypassable: true\ndowngradable: true";

fn body(rule: &RulePolicy) -> String {
    String::from_utf8_lossy(&rule.body.as_ref().unwrap().source).into_owned()
}

/// Checks a running daemon, a restarted one, and both in the strict state.
fn check_in_every_state(org: &Org, mut daemon: Daemon, check: impl Fn(&RulePolicy)) {
    daemon.reload(org);
    assert_eq!(daemon.state(), OrgState::Ok);
    check(&daemon.rule());
    check(&Daemon::start(org).rule());
    std::fs::remove_file(org.org_blob(&daemon)).unwrap();
    daemon.reload(org);
    assert_eq!(daemon.state(), OrgState::Strict);
    check(&daemon.rule());
    check(&Daemon::start(org).rule());
}

// G3
#[test]
fn a_rival_pack_cannot_take_over_a_rule_of_a_required_pack() {
    for (required, rival, mode) in [
        ("platform", "security", "off"),
        ("domain", "security", "enforce"),
        ("security", "security", "enforce"),
        ("domain", "platform", "shadow"),
    ] {
        let org = Org::new();
        org.release("1.0.0", &requiring_only());
        let daemon = Daemon::start(&org);
        let rival_rules = [("r/one", mode, LOOSE)];
        org.install_rival(
            &pack("org/sec", "1.1.0", required),
            &with(pack("own/rival", "1.99.0", rival), &rival_rules),
        );
        check_in_every_state(&org, daemon, |rule| {
            assert_eq!(body(rule), "; org/sec 1.1.0\n", "{required} {rival}");
            assert_eq!(rule.mode, Mode::Enforce, "{required} {rival}");
            assert!(!rule.bypassable && !rule.downgradable);
        });
    }
}

// G3
#[test]
fn a_rival_pack_may_still_tighten_a_required_rule() {
    let org = Org::new();
    org.release("1.0.0", &requiring_only());
    let daemon = Daemon::start(&org);
    let required = [("r/one", "warn", LOOSE)];
    org.install_rival(
        &with(pack("org/sec", "1.1.0", "platform"), &required),
        &pack("own/rival", "1.0.0", "security"),
    );
    check_in_every_state(&org, daemon, |rule| {
        assert_eq!(body(rule), "; org/sec 1.1.0\n");
        assert_eq!(rule.mode, Mode::Enforce);
        assert!(!rule.bypassable && !rule.downgradable);
    });
}

#[test]
fn without_a_system_file_pack_priority_decides_as_before() {
    let org = Org::without_system_file();
    let rival = [("r/one", "off", "")];
    org.install_rival(
        &pack("org/sec", "1.1.0", "platform"),
        &with(pack("own/rival", "1.0.0", "security"), &rival),
    );
    let daemon = Daemon::start(&org);
    assert_eq!(daemon.mode(), Mode::Off);
    assert_eq!(body(&daemon.rule()), "; own/rival 1.0.0\n");
}

#[test]
fn a_bad_document_keeps_the_last_good_one_across_a_restart() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let mut daemon = Daemon::start(&org);
    org.release("1.0.1", "kind: [\n");
    daemon.reload(&org);
    for daemon in [&daemon, &Daemon::start(&org)] {
        assert_eq!(daemon.state(), OrgState::Ok);
        assert_eq!(daemon.servers(), ["org/s1"]);
        assert_eq!(daemon.mode(), Mode::Warn);
        assert!(daemon.settings.org_degraded());
        assert_eq!(daemon.status()["bundle"]["version"], "1.0.0");
    }
}

#[test]
fn the_digest_sequence_and_signer_are_recorded_as_lineage() {
    let org = Org::new();
    org.release("1.0.0", &document(9, "warn"));
    let mut daemon = Daemon::start(&org);
    org.release("1.0.1", &document(10, "warn"));
    let graphs = daemon.reload(&org);
    assert_eq!(graphs.len(), 2);
    let text = serde_json::to_string(&graphs).unwrap();
    let digest = daemon.status()["bundle"]["digest"].clone();
    for wanted in [
        digest.as_str().unwrap(),
        "urn:mcli:signer:admin@test",
        "urn:mcli:org-sequence:org/config/10",
    ] {
        assert!(text.contains(wanted), "{wanted}");
    }
    assert!(!text.contains("forge.example.com"));
    // The store takes every node.
    let dir = tempfile::tempdir().unwrap();
    let mut store = mcli_lineage::ProvStore::open(&dir.path().join("p/lineage.db")).unwrap();
    for graph in &graphs {
        let local = mcli_lineage::Local {
            paths: Vec::new(),
            commit: None,
            recorded_at: SystemTime::now(),
        };
        store.insert(graph, &local).unwrap();
    }
    assert!(daemon.reload(&org).is_empty(), "recorded once");
}

#[derive(Default)]
struct Events(Mutex<Vec<RawEvent>>);

impl EventSink for Events {
    fn emit(&self, event: RawEvent) {
        self.0.lock().unwrap().push(event);
    }
    fn losing(&self) -> bool {
        false
    }
    fn health(&self) -> HealthReport {
        HealthReport {
            component_id: "events".into(),
            interface_id: None,
            status: HealthStatus::Healthy,
            reason: None,
            since: "1970-01-01T00:00:00Z".into(),
            counters: Default::default(),
            detail: Default::default(),
        }
    }
}

#[test]
fn the_socket_serves_approvals_and_events_carry_no_content() {
    let org = Org::new();
    org.release("1.0.0", &document(1, "warn"));
    let daemon = Daemon::start(&org);
    let digest = daemon.status()["bundle"]["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let events = Arc::new(Events::default());

    std::fs::create_dir_all(org.home.socket().parent().unwrap()).unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let (ready, is_ready) = mpsc::channel();
    let (home, settings, sink) = (org.home.clone(), daemon.settings.clone(), events.clone());
    let server = thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::UnixListener::bind(home.socket()).unwrap();
            ready.send(()).unwrap();
            let config = ServerConfig {
                peers: Arc::new(SystemPeer),
                uid: org::me(),
                host: settings.host().clone(),
                max_body: MAX_BODY,
            };
            let deadline = HostLimits::default().deadline;
            let sink = Some(sink as Arc<dyn EventSink>);
            let stopped = async move {
                let _ = stopped.await;
            };
            serve_daemon(
                listener,
                config,
                deadline,
                sink,
                Some(settings),
                Some(home),
                stopped,
            )
            .await
            .unwrap();
        });
    });
    is_ready.recv().unwrap();

    let answer = client::org_mcp(&org.home).unwrap();
    assert_eq!(answer.state, OrgState::Ok);
    assert_eq!(answer.approved()[0].id, "org/s1");

    // A bad release, then nothing at all.
    org.release("1.0.1", "not: a document SECRET-MARKER\n");
    let mut daemon = daemon;
    daemon.reload(&org);
    assert_eq!(client::org_mcp(&org.home).unwrap().state, OrgState::Ok);
    std::fs::remove_file(org.org_blob(&daemon)).unwrap();
    daemon.reload(&org);
    let answer = client::org_mcp(&org.home).unwrap();
    assert_eq!(answer.state, OrgState::Strict);
    assert!(answer.servers.is_empty());

    stop.send(()).unwrap();
    server.join().unwrap();

    let events = events.0.lock().unwrap();
    let kinds: Vec<_> = events.iter().map(|e| e.event_type).collect();
    assert_eq!(
        kinds,
        [
            EventType::ConfigApplied,
            EventType::ConfigRejected,
            EventType::ConfigRejected
        ]
    );
    assert_eq!(events[0].config_revision, digest);
    assert_ne!(
        events[1].config_revision, digest,
        "names the refused bundle"
    );
    assert!(!format!("{events:?}").contains("SECRET-MARKER"));

    // Digest, sequence and signer, as they leave the machine.
    let dir = tempfile::tempdir().unwrap();
    let keys = Keys::load_or_create(&dir.path().join("key")).unwrap();
    let sent: Vec<_> = events
        .iter()
        .map(|event| {
            let bytes = serde_json::to_vec(&scrub(event.clone(), &keys)).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("SECRET-MARKER"));
            let envelope: TelemetryEnvelope = decode(Kind::Telemetry, &bytes).unwrap();
            envelope.bundle
        })
        .collect();
    let applied = sent[0].as_ref().unwrap();
    assert_eq!(applied.digest, digest);
    assert_eq!(applied.sequence, Some(1));
    assert_eq!(applied.signer, "admin@test");
    let refused = sent[1].as_ref().unwrap();
    assert_ne!(refused.digest, digest);
    assert_eq!((refused.sequence, &*refused.signer), (None, "admin@test"));
    // The unreadable release is still the installed one.
    assert_eq!(sent[2], sent[1]);
}
