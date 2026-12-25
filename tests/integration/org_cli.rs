//! ADR 0008 through the real binary, as far as an unprivileged test can go:
//! the publisher's commands, and the refusals. Nothing here can install a
//! system file, so the machine running these tests must have none.

#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;
#[path = "../support/mcp/mod.rs"]
mod upstream;

use std::path::Path;
use std::process::Output;

use mcli_mcp::upstream::{file_digest, tool_digest, Transport};
use serde_json::{json, Value};
use support::{chmod, text, write, Sandbox};
use upstream::Fake;

fn ok(out: Output) -> Output {
    assert!(out.status.success(), "{}", text(&out));
    out
}

/// The command failed and said `why`.
fn refused(out: Output, why: &str) {
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains(why), "{why}: {}", text(&out));
}

fn json_of(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(out)))
}

/// A signing key, and a draft system file trusting it.
fn publisher(sandbox: &Sandbox) {
    let dir = sandbox.dir.path();
    let out = ok(sandbox.mcli(dir, &["pack", "keygen", "--out", "key.pem", "--json"], b""));
    let public = json_of(&out)["public_key"].as_str().unwrap().to_owned();
    write(
        &sandbox.path("org.yaml"),
        &format!(
            "bundle:\n  name: org/config\n  source: {}\n  required: true\n\
             trust:\n  - identity: admin@test\n    key: \"{public}\"\n    roles: [org]\n",
            sandbox.path("repo").display()
        ),
    );
}

#[test]
fn a_bundle_is_started_built_signed_and_checked_against_a_draft() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    publisher(&sandbox);
    ok(sandbox.mcli(dir, &["org", "init", "src"], b""));
    refused(
        sandbox.mcli(dir, &["org", "init", "src"], b""),
        "nothing is overwritten",
    );
    refused(
        sandbox.mcli(dir, &["org", "init", "x", "--name", "a b"], b""),
        "not a pack name",
    );

    let out = ok(sandbox.mcli(
        dir,
        &["org", "build", "src", "--out", "org.mcpack", "--json"],
        b"",
    ));
    let built = json_of(&out);
    assert_eq!(built["sequence"], 1);
    assert_eq!(built["source_file_name"], "org+config@1.0.0.mcpack");

    let sign = ["org", "sign", "org.mcpack", "--key", "key.pem"];
    for late in ["31d", "1"] {
        let args = [&sign[..], &["--expires", late]].concat();
        refused(sandbox.mcli(dir, &args, b""), "at most 30 days");
    }
    ok(sandbox.mcli(dir, &sign, b""));

    let verify = [
        "org",
        "verify",
        "org.mcpack",
        "--trust",
        "org.yaml",
        "--json",
    ];
    let report = json_of(&ok(sandbox.mcli(dir, &verify, b"")));
    assert_eq!(report["signer"], "admin@test");
    assert_eq!(report["digest"], built["digest"]);
    // Without the system file no key is trusted, the draft included.
    refused(
        sandbox.mcli(dir, &["org", "verify", "org.mcpack"], b""),
        "no system file",
    );
    // Pack trust never verifies it.
    refused(
        sandbox.mcli(dir, &["pack", "verify", "org.mcpack"], b""),
        "mcli org verify",
    );
}

#[test]
fn a_document_or_bundle_that_no_machine_would_accept_is_refused() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    publisher(&sandbox);
    ok(sandbox.mcli(dir, &["org", "init", "src"], b""));
    write(
        &sandbox.path("src/org-config.yaml"),
        "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\nsurprise: true\n",
    );
    let build = ["org", "build", "src", "--out", "org.mcpack"];
    refused(sandbox.mcli(dir, &build, b""), "unknown setting");
    assert!(!sandbox.path("org.mcpack").exists());

    write(
        &sandbox.path("plain/mcli-pack.yaml"),
        "apiVersion: mcli/v1\nkind: Pack\nname: a/b\nversion: 1.0.0\nclass: platform\n",
    );
    refused(
        sandbox.mcli(dir, &["org", "build", "plain", "--out", "p.mcpack"], b""),
        "not an organisation bundle",
    );
    ok(sandbox.mcli(dir, &["pack", "build", "plain", "--out", "p.mcpack"], b""));
    refused(
        sandbox.mcli(dir, &["org", "sign", "p.mcpack", "--key", "key.pem"], b""),
        "not an organisation bundle",
    );
}

#[test]
fn trust_checks_the_file_and_then_needs_root() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    publisher(&sandbox);
    write(&sandbox.path("bad.yaml"), "bundle: {}\ntrust: []\n");
    refused(
        sandbox.mcli(dir, &["org", "trust", "--file", "bad.yaml"], b""),
        "bad.yaml",
    );
    if !rustix::process::geteuid().is_root() {
        refused(
            sandbox.mcli(dir, &["org", "trust", "--file", "org.yaml"], b""),
            "needs root",
        );
    }
}

/// `sudo mcli org trust --file` must not be a way to read a file.
#[test]
fn a_candidate_system_file_is_not_followed_or_quoted() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    publisher(&sandbox);
    std::os::unix::fs::symlink(sandbox.path("org.yaml"), sandbox.path("link.yaml")).unwrap();
    refused(
        sandbox.mcli(dir, &["org", "trust", "--file", "link.yaml"], b""),
        "links are not followed",
    );
    write(
        &sandbox.path("secret.pem"),
        "-----BEGIN KEY-----\nSECRETMARKER\n",
    );
    for args in [
        &["org", "trust", "--file", "secret.pem"][..],
        &["org", "verify", "x.mcpack", "--trust", "secret.pem"],
        &[
            "org",
            "verify",
            "x.mcpack",
            "--trust",
            "secret.pem",
            "--json",
        ],
    ] {
        let out = sandbox.mcli(dir, args, b"");
        assert!(!out.status.success(), "{}", text(&out));
        assert!(!text(&out).contains("SECRETMARKER"), "{}", text(&out));
        assert!(text(&out).contains("line "), "{}", text(&out));
    }
}

#[test]
fn without_a_system_file_there_is_no_organisation_layer() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("r");
    let out = ok(sandbox.mcli(&repo, &["org", "status"], b""));
    assert!(
        text(&out).contains("no organisation layer"),
        "{}",
        text(&out)
    );
    let out = ok(sandbox.mcli(&repo, &["org", "status", "--json"], b""));
    assert_eq!(json_of(&out)["system"], Value::Null);

    let out = sandbox.mcli(&repo, &["doctor", "--json"], b"");
    let checks = json_of(&out)["checks"].as_array().unwrap().clone();
    let org = checks
        .iter()
        .find(|c| c["check"] == "organisation")
        .unwrap();
    assert_eq!(org["status"], "ok", "{org}");
    assert!(org["detail"].as_str().unwrap().contains("no system file"));

    let sources = sandbox.mcli_home().join("mcli-sources.yaml");
    write(&sources, "packs: []\ntrust: []\n");
    chmod(&sources, 0o600);
    let out = ok(sandbox.mcli(&repo, &["sync", "--json"], b""));
    assert!(json_of(&out).get("org").is_none(), "{}", text(&out));
}

#[test]
fn probing_records_the_digest_the_daemon_will_hold_the_tool_to() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    let server = sandbox.path("lint.sh");
    write(
        &server,
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  [ -n "$id" ] || continue
  case "$line" in
    *'"method":"initialize"'*)
      r='{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"sh","version":"1"}}' ;;
    *) r='{"tools":[{"name":"echo","description":"Echo","inputSchema":{"type":"object"}},{"name":"extra","inputSchema":{"type":"object"}}]}' ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$r"
done
"#,
    );
    chmod(&server, 0o755);
    let document = |sha256: &str, tool: &str| {
        format!(
            "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\nmcp:\n  servers:\n    - id: org/lint\n      \
             transport: {{stdio: {{command: {}, sha256: \"{sha256}\"}}}}\n      tools: [{{name: {tool}}}]\n",
            server.display()
        )
    };
    ok(sandbox.mcli(dir, &["org", "init", "src"], b""));
    let file = sandbox.path("src/org-config.yaml");
    let build = [
        "org",
        "build",
        "src",
        "--out",
        "org.mcpack",
        "--probe",
        "--json",
    ];

    let pinned = file_digest(&server).unwrap();
    write(
        &file,
        &document(&format!("sha256:{}", "0".repeat(64)), "echo"),
    );
    refused(sandbox.mcli(dir, &build, b""), &pinned);
    write(&file, &document(&pinned, "absent"));
    refused(sandbox.mcli(dir, &build, b""), "offers no tool absent");

    write(&file, &document(&pinned, "echo"));
    let report = json_of(&ok(sandbox.mcli(dir, &build, b"")));
    let digest = tool_digest("Echo", &json!({"type": "object"}));
    assert_eq!(report["probed"][0]["digest"], digest.as_str());
    assert_eq!(report["probed"][0]["changed"], true);
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains(&digest) && !written.contains("extra"),
        "{written}"
    );
    // A second probe finds nothing to change and leaves the file alone.
    let report = json_of(&ok(sandbox.mcli(dir, &build, b"")));
    assert_eq!(report["probed"][0]["changed"], false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
    assert!(Path::new(&sandbox.path("org.mcpack")).exists());
}

#[test]
fn probing_reaches_an_http_server() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let Transport::Http { url } = runtime.block_on(Fake::default().start()) else {
        unreachable!()
    };
    ok(sandbox.mcli(dir, &["org", "init", "src"], b""));
    write(
        &sandbox.path("src/org-config.yaml"),
        &format!(
            "apiVersion: mcli/v1\nkind: OrgConfig\nsequence: 1\nmcp:\n  servers:\n    \
             - id: forge\n      transport: {{http: {{url: \"{url}\"}}}}\n      tools: [{{name: echo}}]\n"
        ),
    );
    let build = [
        "org",
        "build",
        "src",
        "--out",
        "org.mcpack",
        "--probe",
        "--json",
    ];
    let report = json_of(&ok(sandbox.mcli(dir, &build, b"")));
    let digest = tool_digest(upstream::DESCRIPTION, &upstream::schema());
    assert_eq!(report["probed"][0]["digest"], digest.as_str());
}
