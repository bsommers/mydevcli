//! Plan 04: bootstrap, uninstall and doctor against a throwaway account.

#[path = "../support/mod.rs"]
mod support;

use serde_json::{json, Value};
use support::{allow, script, snapshot, text, write, Sandbox};

const THEIRS: &str = r#"{
  "zeta": [1.50, "é"],
  "hooks": {
    "Stop": [{"hooks": [{"type": "command", "command": "their-stop"}]}],
    "PreToolUse": [ {"matcher": "Bash", "hooks": [{"type": "command", "command": "theirs"}]} ]
  },
  "alpha": {"b": 1, "a": 2}
}
"#;

fn run(sandbox: &Sandbox, args: &[&str]) -> std::process::Output {
    sandbox.mcli(&sandbox.home(), args, b"")
}

fn ok(sandbox: &Sandbox, args: &[&str]) -> String {
    let out = run(sandbox, args);
    assert!(out.status.success(), "{args:?}: {}", text(&out));
    text(&out)
}

fn settings(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox.home().join(".claude/settings.json")
}

fn read(sandbox: &Sandbox) -> (String, Value) {
    let raw = std::fs::read_to_string(settings(sandbox)).unwrap();
    let value = serde_json::from_str(&raw).unwrap();
    (raw, value)
}

fn ours(value: &Value, event: &str) -> Vec<Value> {
    value["hooks"][event]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| {
            g["hooks"][0]["args"]
                .to_string()
                .contains("ai:claude-code:")
        })
        .cloned()
        .collect()
}

#[test]
fn settings_are_merged_not_replaced() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), THEIRS);
    ok(&sandbox, &["bootstrap"]);
    let (raw, value) = read(&sandbox);
    // What is not ours keeps its bytes and order.
    assert!(raw.contains(r#"[1.50, "é"]"#), "{raw}");
    assert!(raw.contains(r#"{"b": 1, "a": 2}"#), "{raw}");
    assert!(
        raw.contains("their-stop") && raw.contains(r#""command": "theirs""#),
        "{raw}"
    );
    assert!(raw.find("zeta").unwrap() < raw.find("alpha").unwrap());
    for (event, phase) in [("PreToolUse", "pre"), ("PostToolUse", "post")] {
        let groups = ours(&value, event);
        assert_eq!(groups.len(), 1, "{raw}");
        let hook = &groups[0]["hooks"][0];
        assert_eq!(hook["type"], "command");
        assert!(hook["command"].as_str().unwrap().ends_with("/mcli"));
        assert_eq!(
            hook["args"],
            json!([
                "hook",
                "--home",
                sandbox.mcli_home(),
                format!("ai:claude-code:{phase}")
            ])
        );
        assert!(hook.get("onFailure").is_none(), "nothing fails closed yet");
    }
    let once = snapshot(&sandbox.home());
    ok(&sandbox, &["bootstrap"]);
    assert_eq!(snapshot(&sandbox.home()), once, "idempotent");
}

#[test]
fn the_hook_fails_closed_where_the_policy_says_so() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), "{}\n");
    sandbox.critical(&sandbox.home());
    ok(&sandbox, &["bootstrap"]);
    let (_, value) = read(&sandbox);
    assert_eq!(
        ours(&value, "PreToolUse")[0]["hooks"][0]["onFailure"],
        "block"
    );
}

// 04-TC-06
#[test]
fn unusable_settings_are_left_alone_and_nothing_else_is_installed() {
    for bad in [
        "{ \"hooks\": { // comment\n } }",
        "[1]",
        r#"{"hooks": []}"#,
        r#"{"hooks": {"PreToolUse": {}}}"#,
        r#"{"hooks": {}, "hooks": {}}"#,
    ] {
        let sandbox = Sandbox::new();
        write(&settings(&sandbox), bad);
        let before = snapshot(&sandbox.home());
        let out = run(&sandbox, &["bootstrap"]);
        assert_eq!(out.status.code(), Some(1), "{bad}: {}", text(&out));
        assert!(text(&out).contains("settings.json"), "{}", text(&out));
        assert_eq!(snapshot(&sandbox.home()), before, "{bad}");
        assert!(!sandbox.mcli_home().join("hooks").exists());
    }
}

// 04-TC-06
#[test]
fn a_hand_edit_survives_uninstall() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), THEIRS);
    ok(&sandbox, &["bootstrap"]);
    let (raw, _) = read(&sandbox);
    write(
        &settings(&sandbox),
        &raw.replace("\"alpha\"", "\"mine\": true,\n  \"alpha\""),
    );
    ok(&sandbox, &["bootstrap"]);
    ok(&sandbox, &["uninstall"]);
    let (raw, value) = read(&sandbox);
    assert_eq!(value["mine"], true, "{raw}");
    assert!(!raw.contains("ai:claude-code"), "{raw}");
    assert!(
        raw.contains("their-stop") && raw.contains("theirs"),
        "{raw}"
    );
}

#[test]
fn dry_runs_change_nothing_and_uninstall_restores_every_byte() {
    let sandbox = Sandbox::new();
    write(&sandbox.home().join(".claude/keep"), "x");
    write(
        &sandbox.home().join(".gitconfig"),
        "[user]\n\tname = me # mine\n",
    );
    let before = snapshot(&sandbox.home());
    let mcli_before = snapshot(&sandbox.mcli_home());

    let plan = ok(&sandbox, &["bootstrap", "--dry-run"]);
    assert!(
        plan.contains("settings.json") && plan.contains(".gitconfig"),
        "{plan}"
    );
    assert_eq!(snapshot(&sandbox.home()), before);
    assert_eq!(snapshot(&sandbox.mcli_home()), mcli_before);

    ok(&sandbox, &["bootstrap"]);
    assert!(settings(&sandbox).exists());
    let state: Value =
        serde_json::from_slice(&std::fs::read(sandbox.mcli_home().join("install.json")).unwrap())
            .unwrap();
    let gitconfig = state["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"].as_str().unwrap().ends_with(".gitconfig"))
        .unwrap()
        .clone();
    assert_eq!(gitconfig["prior_sha256"].as_str().unwrap().len(), 64);
    assert!(gitconfig["backup"].is_string());
    assert!(state["previous_hooks_path"].is_null());

    let installed = snapshot(&sandbox.home());
    ok(&sandbox, &["uninstall", "--dry-run"]);
    assert_eq!(snapshot(&sandbox.home()), installed);

    ok(&sandbox, &["uninstall"]);
    assert_eq!(snapshot(&sandbox.home()), before);
    assert_eq!(snapshot(&sandbox.mcli_home()), mcli_before);
    assert!(ok(&sandbox, &["uninstall"]).contains("nothing"));
}

#[test]
fn without_claude_code_only_git_is_wired() {
    let sandbox = Sandbox::new();
    ok(&sandbox, &["bootstrap"]);
    assert!(!sandbox.home().join(".claude").exists());
    ok(&sandbox, &["uninstall"]);
    ok(&sandbox, &["bootstrap", "--surface", "claude-code"]);
    assert!(settings(&sandbox).exists());
    assert!(!sandbox.home().join(".gitconfig").exists());
    let out = run(&sandbox, &["bootstrap", "--surface", "cursor"]);
    assert!(!out.status.success(), "{}", text(&out));
}

#[test]
fn a_symlinked_settings_file_stays_a_symlink() {
    let sandbox = Sandbox::new();
    let real = sandbox.path("user/dotfiles/claude.json");
    write(&real, "{}\n");
    std::fs::create_dir_all(sandbox.home().join(".claude")).unwrap();
    std::os::unix::fs::symlink(&real, settings(&sandbox)).unwrap();
    ok(&sandbox, &["bootstrap"]);
    assert!(settings(&sandbox).is_symlink());
    assert!(std::fs::read_to_string(&real)
        .unwrap()
        .contains("ai:claude-code"));
    ok(&sandbox, &["uninstall"]);
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "{}\n");
}

fn doctor(sandbox: &Sandbox, cwd: &std::path::Path) -> (Option<i32>, Vec<Value>) {
    let out = sandbox.mcli(cwd, &["doctor", "--json"], b"");
    let report: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", text(&out)));
    (
        out.status.code(),
        report["checks"].as_array().unwrap().clone(),
    )
}

fn failures(checks: &[Value]) -> Vec<&Value> {
    checks.iter().filter(|c| c["status"] == "fail").collect()
}

#[test]
fn doctor_passes_a_good_install_and_names_fixes() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), "{}\n");
    let repo = sandbox.repo("r");

    let (code, checks) = doctor(&sandbox, &repo);
    assert_eq!(code, Some(1), "nothing is installed: {checks:?}");
    for check in failures(&checks) {
        assert!(check["fix"].as_str().unwrap().contains("mcli "), "{check}");
    }

    ok(&sandbox, &["bootstrap"]);
    sandbox.fake_daemon(allow());
    let (code, checks) = doctor(&sandbox, &repo);
    assert!(
        failures(&checks).iter().all(|c| c["check"] == "daemon"),
        "{checks:?}"
    );
    let names: Vec<&str> = checks.iter().filter_map(|c| c["check"].as_str()).collect();
    for name in ["daemon", "versions", "git", "claude-code", "repository"] {
        assert!(names.contains(&name), "{names:?}");
    }
    let _ = code;

    write(&settings(&sandbox), r#"{"disableAllHooks": true}"#);
    let (_, checks) = doctor(&sandbox, &repo);
    assert!(
        failures(&checks)
            .iter()
            .any(|c| c["check"] == "claude-code"),
        "{checks:?}"
    );

    let out = sandbox.mcli(&repo, &["doctor"], b"");
    for line in text(&out).lines().filter(|l| l.starts_with("FAIL")) {
        assert!(line.contains("fix: "), "{line}");
    }
}

// 04-TC-02
#[test]
fn doctor_reports_a_repo_that_overrides_the_hooks_path() {
    let sandbox = Sandbox::new();
    ok(&sandbox, &["bootstrap", "--surface", "git"]);
    let repo = sandbox.repo("r");
    script(&repo.join(".husky/pre-commit"), "true");
    sandbox.git_ok(&repo, &["config", "core.hooksPath", ".husky/_"]);
    script(
        &repo.join(".husky/_/pre-commit"),
        "sh \"$(dirname \"$0\")/../pre-commit\"",
    );

    let (code, checks) = doctor(&sandbox, &repo);
    assert_eq!(code, Some(1));
    let check = checks.iter().find(|c| c["check"] == "repository").unwrap();
    assert_eq!(check["status"], "fail", "{check}");
    let fix = check["fix"].as_str().unwrap();
    assert!(fix.contains(".husky/pre-commit"), "{fix}");

    // Running the fix covers the repo.
    let mut shell = sandbox.command("sh");
    shell.args(["-c", fix]).current_dir(&repo);
    assert!(support::feed(shell, b"").status.success());
    let (_, checks) = doctor(&sandbox, &repo);
    let check = checks.iter().find(|c| c["check"] == "repository").unwrap();
    assert_eq!(check["status"], "ok", "{check}");
}

#[test]
fn an_mcli_home_reached_through_a_symlink_installs_twice_and_leaves_nothing() {
    let sandbox = Sandbox::new();
    let link = sandbox.path("link");
    std::os::unix::fs::symlink(sandbox.mcli_home(), &link).unwrap();
    let run = |verb: &str| {
        let mut command = sandbox.command(support::MCLI);
        command.arg(verb).env("MCLI_HOME", &link);
        let out = support::feed(command, b"");
        assert!(out.status.success(), "{}", text(&out));
    };
    let before = snapshot(&sandbox.mcli_home());
    run("bootstrap");
    run("bootstrap");
    run("uninstall");
    assert_eq!(snapshot(&sandbox.mcli_home()), before);
    assert!(!sandbox.home().join(".gitconfig").exists());
}

#[test]
fn a_dangling_settings_symlink_is_left_alone() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.home().join(".claude")).unwrap();
    std::os::unix::fs::symlink("/nonexistent/claude.json", settings(&sandbox)).unwrap();
    let out = run(&sandbox, &["bootstrap"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("dangling"), "{}", text(&out));
    assert!(settings(&sandbox).is_symlink());
}

#[test]
fn an_edited_git_config_keeps_the_edit_and_gets_its_hooks_path_back() {
    let sandbox = Sandbox::new();
    let git = |args: &[&str]| sandbox.git_ok(&sandbox.home(), args);
    git(&["config", "--global", "core.hooksPath", "~/hooks"]);
    ok(&sandbox, &["bootstrap"]);
    git(&["config", "--global", "alias.st", "status"]);
    ok(&sandbox, &["uninstall"]);
    assert_eq!(git(&["config", "--global", "core.hooksPath"]), "~/hooks\n");
    assert_eq!(git(&["config", "--global", "alias.st"]), "status\n");
}

fn claude_json(sandbox: &Sandbox) -> std::path::PathBuf {
    sandbox.home().join(".claude.json")
}

fn servers(sandbox: &Sandbox) -> Value {
    let raw = std::fs::read_to_string(claude_json(sandbox)).unwrap();
    serde_json::from_str::<Value>(&raw).unwrap()["mcpServers"].clone()
}

const THEIR_SERVERS: &str = r#"{
  "numStartups": 7,
  "mcpServers": {
    "theirs": {"type": "stdio", "command": "their-server", "env": {"B": "2", "A": "1"}}
  },
  "projects": {"/p": {"x": 1.50}}
}
"#;

#[test]
fn the_mcp_server_is_registered_beside_theirs_and_removed_again() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), THEIRS);
    write(&claude_json(&sandbox), THEIR_SERVERS);
    let dry = ok(&sandbox, &["bootstrap", "--dry-run"]);
    assert!(dry.contains(".claude.json"), "{dry}");
    let before = snapshot(&sandbox.home());

    ok(&sandbox, &["bootstrap"]);
    let ours = servers(&sandbox)["mcli"].clone();
    assert_eq!(ours["type"], "stdio");
    assert!(ours["command"].as_str().unwrap().ends_with("/mcli"));
    assert_eq!(
        ours["args"],
        json!(["mcp", "serve", "--home", sandbox.mcli_home()])
    );
    let raw = std::fs::read_to_string(claude_json(&sandbox)).unwrap();
    assert!(
        raw.contains(
            r#"{"type": "stdio", "command": "their-server", "env": {"B": "2", "A": "1"}}"#
        ),
        "{raw}"
    );
    assert!(raw.contains(r#"{"/p": {"x": 1.50}}"#), "{raw}");
    let once = snapshot(&sandbox.home());
    ok(&sandbox, &["bootstrap"]);
    assert_eq!(snapshot(&sandbox.home()), once, "idempotent");

    ok(&sandbox, &["uninstall"]);
    assert_eq!(snapshot(&sandbox.home()), before);
}

const SECRET: &str = "sk-do-not-copy-me";

fn with_secret() -> String {
    THEIR_SERVERS.replace("their-server", SECRET)
}

/// Files under the mcli home that hold the secret.
fn copies(sandbox: &Sandbox) -> Vec<std::path::PathBuf> {
    snapshot(&sandbox.mcli_home())
        .into_iter()
        .filter(|(_, (bytes, _))| String::from_utf8_lossy(bytes).contains(SECRET))
        .map(|(path, _)| path)
        .collect()
}

#[test]
fn no_copy_of_claude_json_is_kept() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), THEIRS);
    write(&claude_json(&sandbox), &with_secret());
    let before = snapshot(&sandbox.home());
    ok(&sandbox, &["bootstrap"]);
    assert!(copies(&sandbox).is_empty(), "{:?}", copies(&sandbox));
    let kept = std::fs::read_dir(sandbox.mcli_home().join("backups")).unwrap();
    assert_eq!(kept.count(), 1, "settings.json is still backed up");
    ok(&sandbox, &["uninstall"]);
    assert_eq!(snapshot(&sandbox.home()), before);
}

/// What earlier builds left: a backup of `.claude.json`, named by its hash.
fn leave_an_old_backup(sandbox: &Sandbox, original: &str) -> std::path::PathBuf {
    let path = sandbox.mcli_home().join("install.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let file = state["files"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["surface"] == "claude-code-mcp")
        .unwrap();
    let name = file["prior_sha256"].as_str().unwrap().to_owned();
    file["backup"] = json!(name);
    write(&path, &state.to_string());
    let backup = sandbox.mcli_home().join("backups").join(name);
    write(&backup, original);
    backup
}

#[test]
fn a_backup_from_an_earlier_build_is_deleted() {
    for verb in ["bootstrap", "uninstall"] {
        let sandbox = Sandbox::new();
        write(&settings(&sandbox), THEIRS);
        let original = with_secret();
        write(&claude_json(&sandbox), &original);
        let before = snapshot(&sandbox.home());
        ok(&sandbox, &["bootstrap"]);
        let backup = leave_an_old_backup(&sandbox, &original);
        // One that was written before the record of it was.
        let orphan = backup.with_file_name("orphan");
        write(&orphan, &original);

        ok(&sandbox, &["uninstall", "--dry-run"]);
        assert!(backup.exists(), "a dry run changes nothing");
        // A failure later on must not leave the copy behind.
        write(&settings(&sandbox), "not json");
        let out = run(&sandbox, &[verb]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(
            copies(&sandbox).is_empty(),
            "{verb}: {:?}",
            copies(&sandbox)
        );
        assert!(!orphan.exists());

        write(&settings(&sandbox), THEIRS);
        ok(&sandbox, &["uninstall"]);
        assert_eq!(snapshot(&sandbox.home()), before, "{verb}");
    }
}

#[test]
fn a_backup_that_another_file_also_needs_stays() {
    let sandbox = Sandbox::new();
    write(&settings(&sandbox), "{}\n");
    write(&claude_json(&sandbox), "{}\n");
    let before = snapshot(&sandbox.home());
    ok(&sandbox, &["bootstrap"]);
    leave_an_old_backup(&sandbox, "{}\n");
    ok(&sandbox, &["bootstrap"]);
    ok(&sandbox, &["uninstall"]);
    assert_eq!(snapshot(&sandbox.home()), before);
}

#[test]
fn a_file_we_created_goes_if_only_our_entry_is_in_it() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.home().join(".claude")).unwrap();
    ok(&sandbox, &["bootstrap", "--surface", "claude-code"]);
    let raw = std::fs::read_to_string(claude_json(&sandbox)).unwrap();
    let value: Value = serde_json::from_str(&raw).unwrap();
    write(&claude_json(&sandbox), &value.to_string());
    ok(&sandbox, &["uninstall"]);
    assert!(!claude_json(&sandbox).exists());
}

#[test]
fn uninstall_keeps_what_claude_code_wrote_since() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.home().join(".claude")).unwrap();
    ok(&sandbox, &["bootstrap", "--surface", "claude-code"]);
    // Claude Code rewrites this file all the time.
    let raw = std::fs::read_to_string(claude_json(&sandbox)).unwrap();
    let mut value: Value = serde_json::from_str(&raw).unwrap();
    value["numStartups"] = json!(2);
    value["mcpServers"]["later"] = json!({"command": "later"});
    write(&claude_json(&sandbox), &value.to_string());

    ok(&sandbox, &["uninstall"]);
    let raw = std::fs::read_to_string(claude_json(&sandbox)).unwrap();
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["numStartups"], 2);
    assert_eq!(value["mcpServers"], json!({"later": {"command": "later"}}));
}

#[test]
fn a_server_of_theirs_named_mcli_is_left_alone() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.home().join(".claude")).unwrap();
    let theirs = r#"{"mcpServers": {"mcli": {"command": "mine", "args": []}}}"#;
    write(&claude_json(&sandbox), theirs);
    let said = ok(&sandbox, &["bootstrap", "--surface", "claude-code"]);
    assert!(said.contains("kept"), "{said}");
    assert_eq!(
        std::fs::read_to_string(claude_json(&sandbox)).unwrap(),
        theirs
    );
    ok(&sandbox, &["uninstall"]);
    assert_eq!(
        std::fs::read_to_string(claude_json(&sandbox)).unwrap(),
        theirs
    );
}

#[test]
fn the_mcp_entry_follows_claude_config_dir() {
    let sandbox = Sandbox::new();
    let dir = sandbox.path("elsewhere");
    std::fs::create_dir_all(&dir).unwrap();
    let mut command = sandbox.command(support::MCLI);
    command
        .args(["bootstrap", "--surface", "claude-code"])
        .env("CLAUDE_CONFIG_DIR", &dir);
    let out = command.output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join(".claude.json").exists());
    assert!(!claude_json(&sandbox).exists());
}
