#[path = "../support/packs.rs"]
mod support;

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use mcli_packs::{
    detect_workspace, init_stack, Bundle, FailureKind, LoadOptions, Pin, SyncError, Update,
};
use support::*;

fn load(w: &World) -> mcli_packs::Active {
    w.store()
        .load(&w.trust(), &LoadOptions::new(now()))
        .unwrap()
        .unwrap()
}

// 07-TC-05
#[test]
fn an_offline_source_uses_the_cache_and_a_cold_one_is_disconnected() {
    let w = World::new();
    w.publish("repo", &pack("org/sec", "1.0.0", "security"));
    let config = w.config(vec![w.source("org/sec", "repo")]);
    let first = w.sync(&config);
    std::fs::remove_dir_all(w.path("repo")).unwrap();

    let warm = w.sync(&config);
    assert!(warm.failures.is_empty(), "{:?}", warm.failures);
    assert_eq!(warm.revision, first.revision);
    assert_eq!(warm.degraded, vec!["pack:org/sec:cached".to_string()]);

    let cold = World::new();
    let report = cold.sync(&cold.config(vec![cold.source("org/sec", "nowhere")]));
    assert_eq!(report.failures[0].kind, FailureKind::Disconnected);
    assert!(report
        .degraded
        .contains(&"pack:org/sec:disconnected".to_string()));
    assert!(!report.activated);
    assert!(cold
        .store()
        .load(&cold.trust(), &LoadOptions::new(now()))
        .unwrap()
        .is_none());
}

// 07-TC-07
#[test]
fn a_changed_digest_under_the_lock_is_a_hard_error() {
    let w = World::new();
    w.publish("repo", &pack("org/sec", "1.0.0", "security"));
    let config = w.config(vec![w.source("org/sec", "repo")]);
    w.sync(&config);
    let lock = std::fs::read(w.path("mcli.lock")).unwrap();

    let mut other = pack("org/sec", "1.0.0", "security");
    other.rules = &[("r/two", "enforce", "")];
    w.publish("repo", &other);
    for update in [Update::None, Update::Pack("org/other".into())] {
        let mut options = w.options();
        options.update = update;
        match w.store().sync(&config, &options) {
            Err(SyncError::DigestMismatch { pack, .. }) => assert_eq!(pack, "org/sec"),
            other => panic!("expected a digest mismatch, got {other:?}"),
        }
    }
    assert_eq!(std::fs::read(w.path("mcli.lock")).unwrap(), lock);
    assert!(load(&w).snapshot().rules.contains_key("r/one"));
}

// 07-TC-09
#[test]
fn one_missing_pack_is_reported_and_the_others_compose() {
    let w = World::new();
    let mut a = pack("org/a", "1.0.0", "security");
    a.rules = &[("a", "enforce", "")];
    let mut b = pack("org/b", "1.0.0", "domain");
    b.rules = &[("b", "warn", "")];
    w.publish("ra", &a);
    w.publish("rb", &b);
    std::fs::create_dir_all(w.path("rc")).unwrap();
    let report = w.sync(&w.config(vec![
        w.source("org/a", "ra"),
        w.source("org/b", "rb"),
        w.source("org/c", "rc"),
    ]));
    assert!(report.activated);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].name, "org/c");
    assert_eq!(report.failures[0].kind, FailureKind::Missing);
    assert_eq!(load(&w).snapshot().rules.len(), 2);
}

#[test]
fn oci_is_reported_as_unsupported() {
    let w = World::new();
    let mut source = w.source("org/a", "r");
    source.source = "oci://registry.invalid/a".into();
    let report = w.sync(&w.config(vec![source]));
    assert_eq!(report.failures[0].kind, FailureKind::Unsupported);
}

#[test]
fn floating_applies_to_security_packs_only() {
    let w = World::new();
    let mut sec = pack("org/sec", "1.0.0", "security");
    sec.rules = &[("s", "enforce", "")];
    let mut dom = pack("org/dom", "1.0.0", "domain");
    dom.rules = &[("d", "enforce", "")];
    w.publish("r", &sec);
    w.publish("r", &dom);
    let mut sources = vec![w.source("org/sec", "r"), w.source("org/dom", "r")];
    for s in &mut sources {
        s.pin = Pin::Floating;
        s.constraint = "*".into();
    }
    let config = w.config(sources);
    w.sync(&config);
    for (name, version, class) in [
        ("org/sec", "1.1.0", "security"),
        ("org/sec", "2.0.0", "security"),
        ("org/dom", "1.1.0", "domain"),
    ] {
        w.publish("r", &pack(name, version, class));
    }
    let report = w.sync(&config);
    let versions: Vec<_> = report
        .locked
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect();
    assert_eq!(versions, [("org/dom", "1.0.0"), ("org/sec", "1.1.0")]);
    assert_eq!(report.changed.len(), 1);
    assert_eq!(report.changed[0].name, "org/sec");

    let mut options = w.options();
    options.update = Update::Pack("org/dom".into());
    let updated = w.store().sync(&config, &options).unwrap();
    assert_eq!(updated.locked[0].version, "1.1.0");
}

#[test]
fn an_old_snapshot_is_reported_and_falls_back() {
    let w = World::new();
    w.publish("r", &pack("org/sec", "1.0.0", "security"));
    w.sync(&w.config(vec![w.source("org/sec", "r")]));
    let mut options = LoadOptions::new(now() + Duration::from_secs(100));
    options.max_age = Some(Duration::from_secs(1000));
    let fresh = w.store().load(&w.trust(), &options).unwrap().unwrap();
    assert!(fresh.degraded.is_empty());
    assert_eq!(fresh.snapshot().rules["r/one"].evaluator, "treesitter");
    options.max_age = Some(Duration::from_secs(10));
    let old = w.store().load(&w.trust(), &options).unwrap().unwrap();
    assert_eq!(old.degraded, vec!["pack:org/sec:stale".to_string()]);
    assert_eq!(old.snapshot().rules["r/one"].evaluator, "stale");
    assert_ne!(old.snapshot().revision, fresh.snapshot().revision);
}

#[test]
fn reload_reverifies_against_current_trust() {
    let w = World::new();
    w.publish("r", &pack("org/sec", "1.0.0", "security"));
    w.sync(&w.config(vec![w.source("org/sec", "r")]));
    let other = World::new();
    let err = w
        .store()
        .load(&other.trust(), &LoadOptions::new(now()))
        .unwrap_err();
    assert!(err.to_string().contains("org/sec"), "{err}");
}

#[test]
fn targeting_adds_packs_and_never_drops_security() {
    let w = World::new();
    let repo = w.path("work");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("go.mod"), "module x\n").unwrap();
    let mut sec = pack("org/sec", "1.0.0", "security");
    sec.extra = "targeting: {languages: [python]}\n";
    sec.rules = &[("s", "enforce", "")];
    let mut go = pack("org/go", "1.0.0", "domain");
    go.extra = "targeting: {languages: [go]}\n";
    go.rules = &[("g", "enforce", "")];
    let mut pay = pack("org/pay", "1.0.0", "domain");
    pay.extra = "targeting: {tags: [payments]}\n";
    pay.rules = &[("p", "enforce", "")];
    for p in [&sec, &go, &pay] {
        w.publish("r", p);
    }
    w.sync(
        &w.config(
            ["org/sec", "org/go", "org/pay"]
                .iter()
                .map(|n| w.source(n, "r"))
                .collect(),
        ),
    );
    let active = load(&w);
    let ids = |ws: &mcli_packs::Workspace| {
        active
            .snapshot_for(ws)
            .rules
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    let ws = detect_workspace(&repo);
    assert!(ws.languages.contains("go"));
    assert_eq!(ids(&ws), ["g", "s"]);

    init_stack(&repo, "payments").unwrap();
    init_stack(&repo, "payments").unwrap();
    let ws = detect_workspace(&repo);
    assert_eq!(ids(&ws), ["g", "p", "s"]);
    let lock = std::fs::read(repo.join("mcli.lock")).unwrap();
    mcli_contracts::parse(mcli_contracts::Kind::Lock, &lock).unwrap();
    assert!(init_stack(&repo, "../x").is_err());
    assert!(
        init_stack(&repo, "other").is_err(),
        "existing tags are not rewritten"
    );
}

#[test]
fn sources_config_is_read_from_a_private_file() {
    let w = World::new();
    let file = w.path("mcli-sources.yaml");
    let key = w.key.public_key();
    write_private(
        &file,
        &format!(
            "packs:\n  - {{name: org/a, source: packs, constraint: ^1, pin: floating}}\n\
             trust:\n  - {{identity: org@test, key: \"{key}\"}}\n"
        ),
    );
    let config = mcli_packs::SourcesConfig::load(&file).unwrap();
    assert_eq!(
        config.packs[0].source,
        w.path("packs").display().to_string()
    );
    assert_eq!(config.trust_root(), w.trust());
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(mcli_packs::SourcesConfig::load(&file).is_err());
    }
}

/// A registry serving `/v1/index` and one blob on a loopback port.
fn registry(bytes: Vec<u8>) -> String {
    let digest = Bundle::from_bytes(&bytes).unwrap().digest();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let body = if request.starts_with("GET /v1/index ") {
                format!(
                    r#"{{"packs":[{{"name":"org/a","version":"1.0.0","class":"security","digest":"{digest}"}}]}}"#
                )
                .into_bytes()
            } else {
                bytes.clone()
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    url
}

#[test]
fn a_registry_source_fetches_and_verifies() {
    let w = World::new();
    let mut source = w.source("org/a", "unused");
    source.source = registry(w.signed(&pack("org/a", "1.0.0", "security"), None));
    let report = w.sync(&w.config(vec![source.clone()]));
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(load(&w).snapshot().rules.contains_key("r/one"));

    source.source = "http://registry.invalid".into();
    let cold = World::new();
    let report = cold.sync(&cold.config(vec![source]));
    assert_eq!(report.failures[0].kind, FailureKind::Unsupported);
}

#[test]
fn a_bad_floating_update_keeps_the_locked_release() {
    let w = World::new();
    w.publish("r", &pack("org/sec", "1.0.0", "security"));
    let mut source = w.source("org/sec", "r");
    source.pin = Pin::Floating;
    let config = w.config(vec![source]);
    w.sync(&config);
    let other = World::new();
    let forged = other.signed(&pack("org/sec", "1.1.0", "security"), None);
    w.put("r", "org/sec", "1.1.0", &forged);

    // A new machine holding only the lock.
    std::fs::remove_dir_all(w.path("home")).unwrap();
    let report = w.sync(&config);
    assert_eq!(report.failures[0].kind, FailureKind::Rejected);
    assert_eq!(report.locked[0].version, "1.0.0");
    assert!(report.activated);
    assert!(load(&w).snapshot().rules.contains_key("r/one"));
}

#[test]
fn a_lock_only_run_activates_nothing_and_a_failure_keeps_the_pin() {
    let w = World::new();
    w.publish("r", &pack("org/sec", "1.0.0", "security"));
    let config = w.config(vec![w.source("org/sec", "r")]);
    let mut options = w.options();
    options.activate = false;
    let report = w.store().sync(&config, &options).unwrap();
    assert!(!report.activated);
    assert!(w
        .store()
        .load(&w.trust(), &LoadOptions::new(now()))
        .unwrap()
        .is_none());
    let lock = std::fs::read(w.path("mcli.lock")).unwrap();

    std::fs::remove_dir_all(w.path("r")).unwrap();
    std::fs::remove_dir_all(w.path("home")).unwrap();
    let cold = w.sync(&config);
    assert_eq!(cold.failures[0].kind, FailureKind::Disconnected);
    assert_eq!(std::fs::read(w.path("mcli.lock")).unwrap(), lock);
}
