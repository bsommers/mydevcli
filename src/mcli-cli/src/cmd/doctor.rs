//! Is each surface wired up? Every failure names the command that fixes it.

use std::path::{Path, PathBuf};
use std::process::Command;

use mcli_agent::{client, fallback};
use mcli_core::{Env, McliError};
use mcli_packs::{SystemOrg, SYSTEM_FILE};
use serde_json::{json, Value};

use crate::install::git::{self, quote};
use crate::install::{claude_code, Account, State};

/// `--diff-merges` in the pre-push shim.
const MIN_GIT: (u32, u32) = (2, 31);
/// `onFailure` in Claude Code hooks.
const MIN_CLAUDE: (u32, u32, u32) = (2, 1, 295);

struct Check {
    name: &'static str,
    /// `Err` holds what is wrong and the fix.
    result: Result<String, (String, String)>,
}

/// The report, and whether everything passed.
pub fn run(env: &dyn Env, as_json: bool) -> Result<(String, bool), McliError> {
    let account = Account::resolve(env)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let fail_closed = fallback::load(&account.home).can_fail_closed();
    let checks = [
        daemon(&account),
        versions(&account, fail_closed),
        git_surface(&account),
        claude(&account, fail_closed),
        repository(&account, &cwd),
        organisation(&account),
    ];
    let passed = checks.iter().all(|c| c.result.is_ok());
    if as_json {
        let list: Vec<Value> = checks
            .iter()
            .map(|c| match &c.result {
                Ok(detail) => json!({"check": c.name, "status": "ok", "detail": detail}),
                Err((detail, fix)) => {
                    json!({"check": c.name, "status": "fail", "detail": detail, "fix": fix})
                }
            })
            .collect();
        return Ok((format!("{}\n", json!({ "checks": list })), passed));
    }
    let text = checks
        .iter()
        .map(|c| match &c.result {
            Ok(detail) => format!("ok    {:<12} {detail}\n", c.name),
            Err((detail, fix)) => format!("FAIL  {:<12} {detail}; fix: {fix}\n", c.name),
        })
        .collect();
    Ok((text, passed))
}

fn daemon(account: &Account) -> Check {
    let result = client::plumbing(&account.home)
        .map(|_| format!("answering on {}", account.home.socket().display()))
        .map_err(|e| (e.message, "mcli agent start".to_string()));
    Check {
        name: "daemon",
        result,
    }
}

/// Whether what the system file asks for is in force.
fn organisation(account: &Account) -> Check {
    let result = match SystemOrg::load() {
        Ok(None) => Ok(format!(
            "no system file ({SYSTEM_FILE}): no organisation layer"
        )),
        Err(e) => Err((
            e.to_string(),
            "sudo mcli org trust --file <org.yaml>".to_string(),
        )),
        Ok(Some(system)) => match client::config(&account.home, "GET", "/v1/config", b"") {
            Ok(config) => organisation_health(&config["org"], system.name(), system.required()),
            Err(e) => Err((e.to_string(), "mcli agent start".to_string())),
        },
    };
    Check {
        name: "organisation",
        result,
    }
}

/// `org` of `GET /v1/config`, which is absent when nothing is in force.
fn organisation_health(
    org: &Value,
    name: &str,
    required: bool,
) -> Result<String, (String, String)> {
    let fix = || "mcli sync, then mcli org status".to_string();
    if org.is_null() {
        return match required {
            true => Err((format!("{name} is required and not in force"), fix())),
            false => Ok(format!("optional bundle {name} is not installed")),
        };
    }
    let missing: Vec<&str> = org["missing_packs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let clean = |text: &str| text.replace(char::is_control, "?");
    if let Some(why) = org["error"].as_str() {
        return Err((clean(why), fix()));
    }
    if !missing.is_empty() {
        let missing = clean(&missing.join(", "));
        return Err((format!("required packs not installed: {missing}"), fix()));
    }
    let bundle = &org["bundle"];
    match (org["state"].as_str(), bundle["version"].as_str()) {
        (Some("ok"), Some(version)) => Ok(clean(&format!(
            "{name}@{version}, sequence {}",
            bundle["sequence"]
        ))),
        _ => Err((format!("{name} is not in force"), fix())),
    }
}

/// The first dotted number in a program's `--version` output.
fn version(program: &str) -> Option<(u32, u32, u32)> {
    let out = Command::new(program).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let word = text
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = word.split('.').map(|p| p.parse().unwrap_or(0));
    Some((
        parts.next()?,
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    ))
}

fn versions(account: &Account, fail_closed: bool) -> Check {
    let result = match version("git") {
        Some(git) if (git.0, git.1) >= MIN_GIT => {
            let claude = fail_closed.then(|| version("claude")).flatten();
            match claude.filter(|v| *v < MIN_CLAUDE) {
                Some((a, b, c)) => Err((
                    format!("Claude Code {a}.{b}.{c} cannot fail closed"),
                    "claude update, then mcli bootstrap".into(),
                )),
                None => Ok(format!(
                    "mcli {}, git {}.{}, hooks run {}",
                    env!("CARGO_PKG_VERSION"),
                    git.0,
                    git.1,
                    account.exe.display()
                )),
            }
        }
        _ => Err((
            format!("git {}.{} or newer is needed", MIN_GIT.0, MIN_GIT.1),
            "install a newer git, then mcli bootstrap".into(),
        )),
    };
    Check {
        name: "versions",
        result,
    }
}

fn git_problem(account: &Account) -> Result<Option<String>, McliError> {
    let dir = git::hooks_dir(&account.home);
    let now = git::effective(Path::new("/"))?;
    if now.as_deref().map(Path::new) != Some(&dir) {
        return Ok(Some("global core.hooksPath is not ours".into()));
    }
    let previous = State::load(&account.home)?.and_then(|s| s.previous_hooks_path);
    let plan = git::Plan {
        previous,
        in_file: None,
    };
    for change in plan.scripts(account) {
        use std::os::unix::fs::PermissionsExt;
        let runnable =
            std::fs::metadata(&change.path).is_ok_and(|m| m.permissions().mode() & 0o100 != 0);
        if !runnable || std::fs::read(&change.path).ok() != Some(change.contents) {
            return Ok(Some(format!(
                "{} is missing or out of date",
                change.path.display()
            )));
        }
    }
    Ok(None)
}

fn surface(name: &'static str, problem: Result<Option<String>, McliError>) -> Check {
    let fix = format!("mcli bootstrap --surface {name}");
    let result = match problem {
        Ok(None) => Ok("hooks installed".into()),
        Ok(Some(what)) => Err((what, fix)),
        Err(e) => Err((e.message, fix)),
    };
    Check { name, result }
}

fn git_surface(account: &Account) -> Check {
    surface("git", git_problem(account))
}

fn claude(account: &Account, fail_closed: bool) -> Check {
    if !account.claude_dir.is_dir() {
        return Check {
            name: "claude-code",
            result: Ok("not present".into()),
        };
    }
    let mut check = surface("claude-code", claude_code::problem(account, fail_closed));
    // Reinstalling does not remove a user's own switch.
    if let Err((what, fix)) = &mut check.result {
        if what.starts_with("remove ") {
            *fix = format!("{what}, then run mcli doctor");
        }
    }
    check
}

/// A repository's own `core.hooksPath` outranks the global one.
fn repository(account: &Account, cwd: &Path) -> Check {
    Check {
        name: "repository",
        result: repository_result(account, cwd),
    }
}

fn git_line(cwd: &Path, args: &[&str]) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    out.status
        .success()
        .then(|| PathBuf::from(line.trim_end_matches('\n')))
}

fn repository_result(account: &Account, cwd: &Path) -> Result<String, (String, String)> {
    let Some(top) = git_line(cwd, &["rev-parse", "--show-toplevel"]) else {
        return Ok("not in a repository".into());
    };
    let install = "mcli bootstrap --surface git".to_string();
    let now = git::effective(&top).map_err(|e| (e.message, install.clone()))?;
    let ours = git::hooks_dir(&account.home);
    let Some(theirs) = now.map(|p| top.join(p)) else {
        return Err(("no hooks path is set".into(), install));
    };
    if theirs == ours {
        return Ok(format!("{} is covered", top.display()));
    }
    let global = git::effective(Path::new("/")).ok().flatten();
    if global.map(PathBuf::from).as_deref() != Some(&ours) {
        return Err(("our hooks are not installed".into(), install));
    }
    // Husky points git at `.husky/_`, which runs the files in `.husky`.
    let edit = match theirs.file_name() {
        Some(name) if name == "_" => theirs.parent().unwrap_or(&theirs),
        _ => &theirs,
    };
    let hooks = [("pre-commit", ""), ("pre-push", " \"$@\"")];
    let calls = |name: &str| {
        std::fs::read_to_string(edit.join(name))
            .is_ok_and(|text| text.contains(&format!("git:{name}")))
    };
    if hooks.iter().all(|(name, _)| calls(name)) {
        return Ok(format!("{} calls mcli itself", top.display()));
    }
    let fix: Vec<String> = hooks
        .iter()
        .filter(|(name, _)| !calls(name))
        .map(|(name, args)| {
            let file = quote(&edit.join(name).to_string_lossy());
            let line = format!(
                "{}{args} || exit 1",
                git::shim(account, &format!("git:{name}"))
            );
            format!(
                "{{ [ -e {file} ] || echo '#!/bin/sh' > {file}; }} && \
                 printf '%s\\n' {} >> {file} && chmod +x {file}",
                quote(&line)
            )
        })
        .collect();
    Err((
        format!(
            "{} sets core.hooksPath, so our hooks do not run there",
            top.display()
        ),
        format!(
            "mkdir -p {} && {}",
            quote(&edit.to_string_lossy()),
            fix.join(" && ")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organisation_health_names_what_is_wrong() {
        let health = |org, required| organisation_health(&org, "org/config", required);
        assert!(health(Value::Null, false).is_ok());
        assert!(health(Value::Null, true).is_err());
        let ok = json!({"state": "ok", "error": null, "missing_packs": [],
            "bundle": {"version": "1.0.0", "sequence": 3}});
        assert_eq!(health(ok, true).unwrap(), "org/config@1.0.0, sequence 3");
        let strict = json!({"state": "strict", "error": "expired"});
        assert_eq!(health(strict, false).unwrap_err().0, "expired");
        let missing = json!({"state": "ok", "missing_packs": ["org-security"]});
        let (why, fix) = health(missing, true).unwrap_err();
        assert!(
            why.contains("org-security") && fix.contains("mcli "),
            "{why}"
        );
    }
}
