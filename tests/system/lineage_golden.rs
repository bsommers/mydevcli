//! 13-TC-01 through the real binary: a signed pack, a real daemon, an assistant
//! write and a git commit. Injection waits for plan 09, so the chain starts at
//! the write.

#[path = "../support/mod.rs"]
mod support;

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use support::{chmod, feed, text, write, Sandbox};

const QUERY: &str = include_str!("../../contracts/fixtures/golden/pack/rules/no-raw-sql.scm");
const FIX: &str = include_str!("../../contracts/fixtures/golden/pack/fixes/parameterize.yaml");
const BAD: &str = include_str!("../../contracts/fixtures/golden/input.ts");

const RULE: &str = "urn:mcli:rule:sec/no-raw-sql";
const PACK: &str = "urn:mcli:pack:acme/appsec@1.0.0";
const REFERENCE: &str = "urn:mcli:source:https://example.org/std#4.2";
const SOURCE_FILE: &str = "urn:mcli:source:acme/appsec/rules/sql.scm";

fn ok(out: std::process::Output) -> String {
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(out.stdout).unwrap()
}

/// Sign, publish and sync a pack whose one rule only warns.
fn install_pack(sandbox: &Sandbox) {
    let dir = sandbox.dir.path();
    let out = ok(sandbox.mcli(dir, &["pack", "keygen", "--out", "key.pem", "--json"], b""));
    let public: Value = serde_json::from_str(&out).unwrap();
    let sources = sandbox.mcli_home().join("mcli-sources.yaml");
    write(
        &sources,
        &format!(
            "packs:\n  - name: acme/appsec\n    source: {}\n    constraint: ^1\n    pin: exact\n\
             trust:\n  - identity: org@test\n    key: \"{}\"\n",
            sandbox.path("repo").display(),
            public["public_key"].as_str().unwrap(),
        ),
    );
    chmod(&sources, 0o600);
    write(
        &sandbox.path("src/mcli-pack.yaml"),
        "apiVersion: mcli/v1\nkind: Pack\nname: acme/appsec\nversion: 1.0.0\nclass: security\n\
         rules:\n  - id: sec/no-raw-sql\n    engine: treesitter\n    language: typescript\n    \
         source: rules/sql.scm\n    remediation: rules/fix.yaml\n    severity: high\n    \
         default_mode: warn\n    on_unavailable: warn\n    \
         reference: \"https://example.org/std#4.2\"\n",
    );
    write(&sandbox.path("src/rules/sql.scm"), QUERY);
    write(&sandbox.path("src/rules/fix.yaml"), FIX);
    std::fs::create_dir_all(sandbox.path("repo")).unwrap();
    let bundle = sandbox.path("repo/acme+appsec@1.0.0.mcpack");
    let bundle = bundle.to_str().unwrap();
    ok(sandbox.mcli(dir, &["pack", "build", "src", "--out", bundle], b""));
    let sign = [
        "pack",
        "sign",
        bundle,
        "--key",
        "key.pem",
        "--expires",
        "30d",
    ];
    ok(sandbox.mcli(dir, &sign, b""));
    ok(sandbox.mcli(dir, &["sync"], b""));
}

/// What an assistant's `Write` tool does, then the hook it runs.
fn assistant_writes(sandbox: &Sandbox, repo: &Path, name: &str, content: &str) {
    let file = repo.join(name);
    write(&file, content);
    let input = json!({
        "session_id": "s-1", "cwd": repo, "hook_event_name": "PostToolUse",
        "tool_name": "Write", "tool_input": {"file_path": file, "content": content},
    });
    let mut command = sandbox.command(support::MCLI);
    command
        .args(["hook", "ai:claude-code:post"])
        .current_dir(repo);
    let out = feed(command, input.to_string().as_bytes());
    assert!(out.status.success(), "{}", text(&out));
}

/// Records are stored off the hook path, so wait for them.
fn lineage(sandbox: &Sandbox, repo: &Path, target: &str, until: &[&str]) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let out = sandbox.mcli(repo, &["lineage", target, "--json"], b"");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() && until.iter().all(|u| said.contains(u)) {
            return said;
        }
        assert!(Instant::now() < deadline, "{}", text(&out));
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn get(sandbox: &Sandbox, reference: &str) -> String {
    let mut socket = UnixStream::connect(sandbox.mcli_home().join("run/mcli.sock")).unwrap();
    write!(
        socket,
        "GET /v1/lineage/{reference} HTTP/1.1\r\nHost: mcli\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    socket.read_to_string(&mut reply).unwrap();
    reply
}

// 13-TC-01
#[test]
fn a_written_and_committed_file_reaches_its_pack_rule_and_source() {
    let sandbox = Sandbox::new();
    install_pack(&sandbox);
    ok(sandbox.mcli(sandbox.dir.path(), &["bootstrap", "--surface", "git"], b""));
    ok(sandbox.mcli(sandbox.dir.path(), &["agent", "start"], b""));
    let repo = sandbox.repo("r");

    assistant_writes(&sandbox, &repo, "users.ts", BAD);
    let clean = "export const limit = 10;\n";
    assistant_writes(&sandbox, &repo, "clean.ts", clean);
    write(&repo.join("hand.ts"), "// typed by a person\n");
    sandbox.git_ok(&repo, &["add", "-A"]);
    let committed = sandbox.git(&repo, &["commit", "-qm", "x"]);
    assert!(committed.status.success(), "{}", text(&committed));
    assert!(
        !text(&committed).contains("lineage"),
        "{}",
        text(&committed)
    );

    let chain = [RULE, PACK, REFERENCE, SOURCE_FILE, "prov:wasGeneratedBy"];
    let said = lineage(&sandbox, &repo, "users.ts", &chain);
    let export: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(export["found"], true);
    assert_eq!(export["schema"], "mcli.lineage.export/v1");
    assert!(export["graph"]["@graph"].is_array());
    assert!(export.get("provenance").is_none());
    assert!(export["note"].as_str().unwrap().contains("not proof"));
    let blob = sandbox.git_ok(&repo, &["rev-parse", "HEAD:users.ts"]);
    for local in ["users.ts", repo.to_str().unwrap(), blob.trim()] {
        assert!(!said.contains(local), "{local} exported: {said}");
    }

    // No finding names a rule, yet the revision in force leads to the pack.
    let said = lineage(&sandbox, &repo, "clean.ts", &[PACK, SOURCE_FILE]);
    assert!(said.contains(r#""found":true"#), "{said}");
    assert!(!said.contains(RULE), "a rule it did not meet: {said}");

    let shown = ok(sandbox.mcli(&repo, &["lineage", "users.ts"], b""));
    assert!(
        shown.contains("path: ") && shown.contains("users.ts"),
        "{shown}"
    );

    let head = sandbox.git_ok(&repo, &["rev-parse", "HEAD"]);
    let by_commit = lineage(&sandbox, &repo, "HEAD", &[RULE, REFERENCE]);
    assert!(by_commit.contains(r#""found":true"#), "{by_commit}");

    let hand = ok(sandbox.mcli(&repo, &["lineage", "hand.ts"], b""));
    assert!(hand.contains("no lineage recorded"), "{hand}");
    assert!(!hand.contains("urn:mcli:activity"), "{hand}");

    for reference in [head.trim(), blob.trim()] {
        let reply = get(&sandbox, reference);
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        assert!(
            reply.contains(RULE) && !reply.contains("users.ts"),
            "{reply}"
        );
    }
    let reply = get(&sandbox, "not-a-reference");
    assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
}
