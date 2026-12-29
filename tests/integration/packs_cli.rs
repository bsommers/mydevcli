//! Plans 06 and 07 through the real binary: build, sign, sync, a real daemon,
//! real git hooks, `patch apply`, and the other pack verbs.

#[path = "../support/mod.rs"]
mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::Value;
use support::{chmod, text, write, Sandbox};

const QUERY: &str = include_str!("../../contracts/fixtures/golden/pack/rules/no-raw-sql.scm");
const FIX: &str = include_str!("../../contracts/fixtures/golden/pack/fixes/parameterize.yaml");
const BAD: &str = include_str!("../../contracts/fixtures/golden/input.ts");

fn ok(out: Output) -> String {
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8(out.stdout).unwrap()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(out)))
}

fn source_tree(dir: &Path, version: &str) {
    write(
        &dir.join("mcli-pack.yaml"),
        &format!(
            "apiVersion: mcli/v1\nkind: Pack\nname: acme/appsec\nversion: {version}\n\
             class: security\nrules:\n  - id: sec/no-raw-sql\n    engine: treesitter\n    \
             language: typescript\n    source: rules/sql.scm\n    remediation: rules/fix.yaml\n    \
             severity: high\n    default_mode: enforce\n    on_unavailable: fail_closed\n"
        ),
    );
    write(&dir.join("rules/sql.scm"), QUERY);
    write(&dir.join("rules/fix.yaml"), FIX);
}

/// Key, trust, and a signed release in the directory source `repo`.
fn publish(sandbox: &Sandbox, version: &str) -> PathBuf {
    let dir = sandbox.dir.path();
    let key = sandbox.path("key.pem");
    if !key.exists() {
        let out = sandbox.mcli(dir, &["pack", "keygen", "--out", "key.pem", "--json"], b"");
        let public = json(&out)["public_key"].as_str().unwrap().to_owned();
        let sources = sandbox.mcli_home().join("mcli-sources.yaml");
        write(
            &sources,
            &format!(
                "packs:\n  - name: acme/appsec\n    source: {}\n    constraint: ^1\n    \
                 pin: exact\ntrust:\n  - identity: org@test\n    key: \"{public}\"\n",
                sandbox.path("repo").display()
            ),
        );
        chmod(&sources, 0o600);
    }
    source_tree(&sandbox.path("src"), version);
    let bundle = sandbox.path(&format!("repo/acme+appsec@{version}.mcpack"));
    std::fs::create_dir_all(bundle.parent().unwrap()).unwrap();
    let bundle_arg = bundle.to_str().unwrap();
    ok(sandbox.mcli(dir, &["pack", "build", "src", "--out", bundle_arg], b""));
    let sign = [
        "pack",
        "sign",
        bundle_arg,
        "--key",
        "key.pem",
        "--expires",
        "30d",
    ];
    ok(sandbox.mcli(dir, &sign, b""));
    bundle
}

fn patch_id(output: &str) -> Option<&str> {
    let (_, rest) = output.split_once("mcli patch apply ")?;
    rest.split_whitespace().next()
}

#[test]
fn a_signed_pack_is_enforced_patched_and_a_tampered_one_warns() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path().to_path_buf();
    let bundle = publish(&sandbox, "1.0.0");
    let verified = ok(sandbox.mcli(&dir, &["pack", "verify", bundle.to_str().unwrap()], b""));
    assert!(verified.contains("acme/appsec@1.0.0") && verified.contains("org@test"));

    let out = sandbox.mcli(&dir, &["sync", "--json"], b"");
    assert!(out.status.success(), "{}", text(&out));
    let report = json(&out);
    assert_eq!(report["activated"], true);
    assert_eq!(report["packs"][0]["version"], "1.0.0");
    let digest = report["packs"][0]["digest"].as_str().unwrap().to_owned();

    ok(sandbox.mcli(&dir, &["bootstrap", "--surface", "git"], b""));
    ok(sandbox.mcli(&dir, &["agent", "start"], b""));
    let repo = sandbox.repo("r");
    write(&repo.join("users.ts"), BAD);
    sandbox.git_ok(&repo, &["add", "-A"]);
    let blocked = sandbox.git(&repo, &["commit", "-qm", "x"]);
    let said = text(&blocked);
    assert!(!blocked.status.success(), "{said}");
    assert!(
        said.contains("sec/no-raw-sql") && said.contains("+++ b/users.ts"),
        "{said}"
    );
    // The hook changed nothing (G8).
    assert_eq!(std::fs::read_to_string(repo.join("users.ts")).unwrap(), BAD);

    let id = patch_id(&said).expect(&said).to_owned();
    let saved = sandbox.mcli_home().join(format!("patches/{id}.json"));
    let mode = std::fs::metadata(&saved).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let applied = sandbox.mcli(&dir, &["patch", "apply", &id, "--json"], b"");
    assert!(applied.status.success(), "{}", text(&applied));
    let fixed = std::fs::read_to_string(repo.join("users.ts")).unwrap();
    assert!(fixed.contains("$1\", [id]"), "{fixed}");
    let again = sandbox.mcli(&dir, &["patch", "apply", &id], b"");
    assert!(text(&again).contains("changed since"), "{}", text(&again));
    sandbox.git_ok(&repo, &["add", "-A"]);
    sandbox.git_ok(&repo, &["commit", "-qm", "fixed"]);

    // After a tool wrote the file, the assistant is told how to apply the fix.
    let file = repo.join("late.ts");
    write(&file, BAD);
    let call = |event: &str| {
        let input = serde_json::json!({
            "cwd": repo, "hook_event_name": event, "tool_name": "Write",
            "tool_input": {"file_path": file, "content": BAD},
        });
        let hook = ["hook", "ai:claude-code:post"];
        sandbox.mcli(&repo, &hook, input.to_string().as_bytes())
    };
    let before = text(&call("PreToolUse"));
    assert!(
        before.contains("+++ b/late.ts") && patch_id(&before).is_none(),
        "{before}"
    );
    let after = text(&call("PostToolUse"));
    let id = patch_id(&after).expect(&after).to_owned();
    ok(sandbox.mcli(&dir, &["patch", "apply", &id], b""));
    assert!(std::fs::read_to_string(&file)
        .unwrap()
        .contains("$1\", [id]"));

    // A damaged installed pack is reported and does not block.
    ok(sandbox.mcli(&dir, &["agent", "stop"], b""));
    let name = digest.strip_prefix("sha256:").unwrap();
    let blob = sandbox
        .mcli_home()
        .join(format!("packs/blobs/{name}.mcpack"));
    let mut bytes = std::fs::read(&blob).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&blob, bytes).unwrap();
    ok(sandbox.mcli(&dir, &["agent", "start"], b""));
    write(&repo.join("more.ts"), BAD);
    sandbox.git_ok(&repo, &["add", "-A"]);
    let warned = sandbox.git(&repo, &["commit", "-qm", "y"]);
    let said = text(&warned);
    assert!(warned.status.success(), "{said}");
    assert!(said.contains("not fully checked: packs"), "{said}");
}

#[test]
fn init_and_lock_write_the_repository_lock_without_activating() {
    let sandbox = Sandbox::new();
    publish(&sandbox, "1.0.0");
    let repo = sandbox.repo("r");

    let out = sandbox.mcli(&repo, &["init", "--stack", "web", "--json"], b"");
    assert_eq!(json(&out)["lock"], "created");
    let lock = repo.join("mcli.lock");
    let out = sandbox.mcli(&repo, &["lock", "--json"], b"");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(json(&out)["activated"], false);
    assert!(std::fs::read_to_string(&lock).unwrap().contains("1.0.0"));
    assert!(!sandbox.mcli_home().join("packs/state.json").exists());

    // A newer release moves the lock only on request.
    publish(&sandbox, "1.1.0");
    ok(sandbox.mcli(&repo, &["lock"], b""));
    assert!(!std::fs::read_to_string(&lock).unwrap().contains("1.1.0"));
    ok(sandbox.mcli(&repo, &["lock", "--update", "acme/appsec"], b""));
    let locked = std::fs::read_to_string(&lock).unwrap();
    assert!(locked.contains("1.1.0"), "{locked}");

    let out = sandbox.mcli(&repo, &["init", "--stack", "web"], b"");
    assert!(text(&out).contains("mcli.lock kept"), "{}", text(&out));
    assert_eq!(std::fs::read_to_string(&lock).unwrap(), locked);
    let out = sandbox.mcli(&repo, &["lock", "--update", "acme/none"], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
}

#[test]
fn sync_moves_an_exact_pin_only_with_update() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path().to_path_buf();
    publish(&sandbox, "1.0.0");
    let out = sandbox.mcli(&dir, &["sync", "--json"], b"");
    assert_eq!(json(&out)["packs"][0]["version"], "1.0.0", "{}", text(&out));

    // A newer release leaves an exact pin where it is.
    publish(&sandbox, "1.1.0");
    let out = sandbox.mcli(&dir, &["sync", "--json"], b"");
    assert_eq!(json(&out)["packs"][0]["version"], "1.0.0", "{}", text(&out));

    // An unknown name is refused before anything moves.
    let out = sandbox.mcli(&dir, &["sync", "--update", "acme/none"], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let out = sandbox.mcli(&dir, &["sync", "--json"], b"");
    assert_eq!(json(&out)["packs"][0]["version"], "1.0.0", "{}", text(&out));

    // `--update` with no name moves every pack; a name moves just that one.
    let out = sandbox.mcli(&dir, &["sync", "--update", "acme/appsec", "--json"], b"");
    assert_eq!(json(&out)["packs"][0]["version"], "1.1.0", "{}", text(&out));
    publish(&sandbox, "1.2.0");
    let out = sandbox.mcli(&dir, &["sync", "--update", "--json"], b"");
    assert_eq!(json(&out)["packs"][0]["version"], "1.2.0", "{}", text(&out));
}

#[test]
fn sync_fails_loudly_and_refuses_a_downgrade() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path().to_path_buf();
    let out = sandbox.mcli(&dir, &["sync"], b"");
    assert!(text(&out).contains("hint:"), "{}", text(&out));

    let newer = publish(&sandbox, "1.1.0");
    ok(sandbox.mcli(&dir, &["sync"], b""));
    std::fs::remove_file(newer).unwrap();
    publish(&sandbox, "1.0.0");
    let out = sandbox.mcli(&dir, &["sync", "--json"], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(json(&out)["failures"][0]["kind"], "downgrade");
    // The home lock still pins 1.1.0, so the flag alone decides about the floor.
    std::fs::remove_file(sandbox.mcli_home().join("mcli.lock")).unwrap();
    let out = sandbox.mcli(&dir, &["sync"], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
}

#[test]
fn keys_are_private_never_overwritten_and_bad_bundles_do_not_verify() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path().to_path_buf();
    let bundle = publish(&sandbox, "1.0.0");
    let key = sandbox.path("key.pem");
    let mode = std::fs::metadata(&key).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let before = std::fs::read(&key).unwrap();
    let out = sandbox.mcli(&dir, &["pack", "keygen", "--out", "key.pem"], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert_eq!(std::fs::read(&key).unwrap(), before);

    let arg = bundle.to_str().unwrap();
    chmod(&key, 0o644);
    let out = sandbox.mcli(&dir, &["pack", "sign", arg, "--key", "key.pem"], b"");
    assert!(text(&out).contains("chmod 600"), "{}", text(&out));
    chmod(&key, 0o600);
    let expired = ["pack", "sign", arg, "--key", "key.pem", "--expires", "1"];
    ok(sandbox.mcli(&dir, &expired, b""));
    let out = sandbox.mcli(&dir, &["pack", "verify", arg], b"");
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("expired"), "{}", text(&out));
}

// 24-TC-02 with the real daemon and a signed rule: `check` and `pre-commit`
// reach the same verdict and offer the same patch.
#[test]
fn check_and_pre_commit_agree() {
    let sandbox = Sandbox::new();
    let dir = sandbox.dir.path().to_path_buf();
    publish(&sandbox, "1.0.0");
    ok(sandbox.mcli(&dir, &["sync"], b""));
    ok(sandbox.mcli(&dir, &["bootstrap", "--surface", "git"], b""));
    ok(sandbox.mcli(&dir, &["agent", "start"], b""));
    let repo = sandbox.repo("r");
    write(&repo.join("users.ts"), BAD);
    sandbox.git_ok(&repo, &["add", "-A"]);

    let checked = sandbox.mcli(&repo, &["check"], b"");
    let hooked = sandbox.git(&repo, &["commit", "-qm", "x"]);
    assert_eq!(checked.status.code(), Some(1), "{}", text(&checked));
    assert!(!hooked.status.success(), "{}", text(&hooked));
    // The hook prefixes its lines and says so first; the content is the same.
    let hook_lines: Vec<String> = text(&hooked)
        .lines()
        .filter_map(|l| l.strip_prefix("mcli: ").map(str::to_owned))
        .collect();
    let mut check_lines: Vec<String> = text(&checked).lines().map(str::to_owned).collect();
    assert_eq!(check_lines.pop().as_deref(), Some("check: blocked"));
    assert_eq!(check_lines, hook_lines);
    assert!(check_lines.iter().any(|l| l.starts_with("sec/no-raw-sql")));
}
