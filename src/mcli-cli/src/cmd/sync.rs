//! `mcli sync`, `lock` and `init` (plan 07). Pack sources and trust come from
//! the mcli home, never from the repository. The organisation bundle's come
//! from the system file alone (ADR 0008).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mcli_agent::rules::SOURCES_FILE;
use mcli_config::parse_org;
use mcli_contracts::{decode, read_limited, Kind, Lock, LockedPack, RequiredPack};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_packs::{
    detect_workspace, init_stack, ConflictKind, OrgSyncReport, SourcesConfig, Store, SyncError,
    SyncOptions, SyncReport, SystemError, SystemOrg, Update, Workspace,
};
use serde_json::{json, Value};

use crate::cmd::config;
use crate::{exit, hook, patches, Outcome};

pub(crate) fn sources(home: &McliHome) -> Result<SourcesConfig, McliError> {
    let path = home.root().join(SOURCES_FILE);
    let hint = format!(
        "list `packs` and `trust` in {}, writable only by you",
        path.display()
    );
    SourcesConfig::load(&path)
        .map_err(|e| McliError::new(ErrorCode::Environment, e.to_string()).hint(hint))
}

fn repository() -> Result<PathBuf, McliError> {
    let cwd = std::env::current_dir()
        .map_err(|e| McliError::new(ErrorCode::Path, format!("current directory: {e}")))?;
    Ok(hook::project_root(&cwd))
}

fn failed(e: SyncError) -> McliError {
    let code = match e {
        SyncError::Config(_) => ErrorCode::Environment,
        _ => ErrorCode::Io,
    };
    McliError::new(code, e.to_string())
}

/// Text from a pack or source must not drive the terminal.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn lines(report: &SyncReport) -> String {
    let mut out = String::new();
    for p in &report.locked {
        out.push_str(&format!(
            "{}@{} {} signed by {}\n",
            clean(&p.name),
            clean(&p.version),
            clean(&p.digest),
            clean(&p.signer),
        ));
    }
    for c in &report.changed {
        out.push_str(&format!(
            "changed {} {} -> {}\n",
            clean(&c.name),
            clean(c.from.as_deref().unwrap_or("none")),
            clean(&c.to),
        ));
    }
    for c in &report.conflicts {
        out.push_str(&format!(
            "conflict {}: {} used, {} {}\n",
            clean(&c.rule_id),
            clean(&c.winner),
            clean(&c.loser),
            match c.kind {
                ConflictKind::Overridden => "overridden",
                ConflictKind::WeakeningIgnored => "tried to weaken it; ignored",
            },
        ));
    }
    for f in &report.failures {
        out.push_str(&format!(
            "failed {}: {}\n",
            clean(&f.name),
            clean(&f.message)
        ));
    }
    if !report.degraded.is_empty() {
        out.push_str(&format!(
            "degraded: {}\n",
            clean(&report.degraded.join(", "))
        ));
    }
    out
}

/// What became of the organisation bundle and of what it requires.
#[derive(Default)]
struct Org {
    about: Value,
    text: String,
    degraded: Vec<String>,
    failed: bool,
}

impl Org {
    fn synced(report: &OrgSyncReport, name: &str) -> Self {
        let installed = report.version.as_deref().unwrap_or("none");
        let mut text = format!("organisation {}@{}\n", clean(name), clean(installed));
        if let Some(c) = &report.changed {
            text.push_str(&format!(
                "changed {} {} -> {}\n",
                clean(&c.name),
                clean(c.from.as_deref().unwrap_or("none")),
                clean(&c.to),
            ));
        }
        if let Some(f) = &report.failure {
            text.push_str(&format!(
                "failed {}: {}\n",
                clean(&f.name),
                clean(&f.message)
            ));
        }
        Self {
            about: json!({
                "name": name,
                "version": report.version,
                "changed": report.changed.as_ref().map(|c| json!({"from": c.from, "to": c.to})),
                "failure": report.failure.as_ref().map(|f| json!({
                    "kind": format!("{:?}", f.kind).to_lowercase(),
                    "message": f.message,
                })),
            }),
            text,
            degraded: report.degraded.clone(),
            failed: report.failure.is_some(),
        }
    }

    fn unusable(e: &SystemError) -> Self {
        Self {
            about: json!({"error": e.to_string()}),
            text: format!("failed organisation: {}\n", clean(&e.to_string())),
            degraded: vec!["org:system-file".into()],
            failed: true,
        }
    }

    /// Records the required packs that `packs` does not satisfy.
    fn require(&mut self, required: &[RequiredPack], packs: &[LockedPack]) {
        for wanted in unmet(required, packs) {
            let floor = wanted
                .min_version
                .as_ref()
                .map_or_else(String::new, |v| format!(" >={v}"));
            self.text.push_str(&format!(
                "failed {}{floor}: required by the organisation and not installed; \
                 configure it in {SOURCES_FILE}\n",
                clean(&wanted.name),
            ));
            self.degraded.push(format!("org:require:{}", wanted.name));
            self.failed = true;
        }
    }
}

/// The required packs with no entry of that name at `min_version` or above.
fn unmet<'a>(required: &'a [RequiredPack], packs: &[LockedPack]) -> Vec<&'a RequiredPack> {
    let version = |v: &str| semver::Version::parse(v).ok();
    let met = |wanted: &RequiredPack| {
        let floor = wanted.min_version.as_deref().and_then(version);
        packs.iter().any(|p| {
            p.name == wanted.name
                && floor
                    .as_ref()
                    .is_none_or(|floor| version(&p.version).is_some_and(|v| v >= *floor))
        })
    };
    required.iter().filter(|r| !met(r)).collect()
}

/// What signed policy requires: from the installed bundle, and from the daemon,
/// which keeps the last verified list when the bundle stops verifying and may
/// not have read a bundle synced a moment ago. `None` if neither could say.
fn required_now(
    home: &McliHome,
    store: &Store,
    system: Option<&SystemOrg>,
) -> Option<Vec<RequiredPack>> {
    let installed = system
        .and_then(|s| store.load_org(s, SystemTime::now()).ok())
        .and_then(|bundle| parse_org(bundle.config()).ok())
        .map(|document| document.layer.doc.require_packs);
    let daemon = config::ask(home, "GET", "/v1/config", b"").ok().map(|c| {
        serde_json::from_value::<Vec<RequiredPack>>(c["org"]["require_packs"].clone())
            .unwrap_or_default()
    });
    if installed.is_none() && daemon.is_none() {
        return None;
    }
    let mut all = installed.unwrap_or_default();
    for wanted in daemon.unwrap_or_default() {
        if !all.contains(&wanted) {
            all.push(wanted);
        }
    }
    Some(all)
}

/// Exit 1 when anything failed, after reporting everything.
fn outcome(
    report: &SyncReport,
    org: Option<&Org>,
    lock: &Path,
    last: &str,
    as_json: bool,
) -> Outcome {
    let stdout = if as_json {
        let failures: Vec<_> = report
            .failures
            .iter()
            .map(|f| {
                json!({
                    "name": f.name,
                    "kind": format!("{:?}", f.kind).to_lowercase(),
                    "message": f.message,
                })
            })
            .collect();
        let changed: Vec<_> = report
            .changed
            .iter()
            .map(|c| json!({"name": c.name, "from": c.from, "to": c.to}))
            .collect();
        let conflicts: Vec<_> = report
            .conflicts
            .iter()
            .map(|c| {
                json!({
                    "rule_id": c.rule_id,
                    "winner": c.winner,
                    "loser": c.loser,
                    "weakening_ignored": c.kind == ConflictKind::WeakeningIgnored,
                })
            })
            .collect();
        let degraded: Vec<&String> = report
            .degraded
            .iter()
            .chain(org.iter().flat_map(|o| &o.degraded))
            .collect();
        let mut about = json!({
            "lock": lock.to_string_lossy(),
            "packs": report.locked,
            "failures": failures,
            "changed": changed,
            "conflicts": conflicts,
            "degraded": degraded,
            "revision": report.revision,
            "activated": report.activated,
        });
        if let Some(org) = org {
            about["org"] = org.about.clone();
        }
        format!("{about}\n")
    } else {
        let org = org.map_or_else(String::new, |o| {
            let degraded = match o.degraded.is_empty() {
                true => String::new(),
                false => format!("degraded: {}\n", clean(&o.degraded.join(", "))),
            };
            format!("{}{degraded}", o.text)
        });
        format!("{org}{}{last}\n", lines(report))
    };
    Outcome {
        code: if report.failures.is_empty() && !org.is_some_and(|o| o.failed) {
            exit::OK
        } else {
            exit::FAILED
        },
        ..Outcome::success(stdout)
    }
}

pub fn sync(
    env: &dyn Env,
    allow_downgrade: bool,
    update: Option<Option<String>>,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let home = McliHome::resolve(env)?;
    home.ensure()?;
    let store = Store::new(home.root());
    let mut options = SyncOptions::new(store.home_lock(), SystemTime::now());
    options.allow_downgrade = allow_downgrade;
    options.update = match update {
        None => Update::None,
        Some(None) => Update::All,
        Some(Some(pack)) => {
            if !sources(&home)?.packs.iter().any(|p| p.name == pack) {
                return Err(McliError::new(
                    ErrorCode::Environment,
                    format!("pack {pack} is not configured"),
                )
                .hint(format!("see `packs` in {SOURCES_FILE} in the mcli home")));
            }
            Update::Pack(pack)
        }
    };
    // First, so that a problem with the user's sources cannot hold back policy.
    let system = SystemOrg::load();
    let mut org = match &system {
        Ok(None) => None,
        Ok(Some(system)) => {
            let report = store.sync_org(system, options.now).map_err(failed)?;
            Some(Org::synced(&report, system.name()))
        }
        Err(e) => Some(Org::unusable(e)),
    };
    // A machine may have organisation policy and no packs of its own. With no
    // file there is nothing to sync, which must not deactivate what is there.
    let unconfigured = org.is_some()
        && home
            .root()
            .join(SOURCES_FILE)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let packs = match unconfigured {
        true => Ok(SyncReport::default()),
        false => sources(&home).and_then(|c| store.sync(&c, &options).map_err(failed)),
    };
    let report = match (packs, &org) {
        (Ok(report), _) => report,
        (Err(e), Some(org)) => {
            return Ok(Outcome {
                code: exit::FAILED,
                stdout: org.text.clone(),
                stderr: format!("error: {e}\n"),
            })
        }
        (Err(e), None) => return Err(e),
    };
    if let Some(org) = &mut org {
        match required_now(&home, &store, system.as_ref().ok().and_then(Option::as_ref)) {
            Some(required) => org.require(&required, &report.locked),
            None => org.degraded.push("org:require:unknown".into()),
        }
    }
    let changed = org.as_ref().is_some_and(|o| !o.about["changed"].is_null());
    let last = if report.activated || changed {
        "activated; a running agent picks it up within seconds"
    } else {
        "nothing activated"
    };
    Ok(outcome(
        &report,
        org.as_ref(),
        &options.lock_path,
        last,
        as_json,
    ))
}

/// The lock for `workspace`. Detection chooses among the configured packs, and
/// never removes one in `required` (G3).
fn lock_packs(
    store: &Store,
    config: &SourcesConfig,
    mut options: SyncOptions,
    workspace: Workspace,
    required: &[RequiredPack],
) -> Result<SyncReport, McliError> {
    if required.is_empty() {
        options.workspace = Some(workspace);
        return store.sync(config, &options).map_err(failed);
    }
    // Everything first, so that no pin is lost; then what detection selects.
    let mut report = store.sync(config, &options).map_err(failed)?;
    options.update = Update::None;
    options.workspace = Some(workspace);
    let selected = store.sync(config, &options).map_err(failed)?;
    let keep: BTreeSet<&str> = selected
        .locked
        .iter()
        .map(|p| p.name.as_str())
        .chain(required.iter().map(|r| r.name.as_str()))
        .collect();
    report.locked.retain(|p| keep.contains(p.name.as_str()));
    rewrite_lock(&options.lock_path, &report.locked)?;
    Ok(report)
}

/// Puts `packs` in the lock that a sync just wrote, if it wrote one.
fn rewrite_lock(path: &Path, packs: &[LockedPack]) -> Result<(), McliError> {
    let io = |why: String| McliError::new(ErrorCode::Io, format!("{}: {why}", path.display()));
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    let bytes = read_limited(path).map_err(|e| io(e.message))?;
    let mut lock: Lock = decode(Kind::Lock, &bytes).map_err(|faults| io(faults[0].to_string()))?;
    if lock.packs == packs {
        return Ok(());
    }
    lock.packs = packs.to_vec();
    let text = lock.canonical_json().map_err(|e| io(e.to_string()))?;
    patches::replace(path, text.as_bytes(), 0o644).map_err(|e| io(e.to_string()))
}

pub fn lock(env: &dyn Env, update: Option<String>, as_json: bool) -> Result<Outcome, McliError> {
    let home = McliHome::resolve(env)?;
    home.ensure()?;
    let config = sources(&home)?;
    let root = repository()?;
    let lock_path = root.join("mcli.lock");
    let mut options = SyncOptions::new(lock_path.clone(), SystemTime::now());
    options.activate = false;
    if let Some(pack) = update {
        if !config.packs.iter().any(|p| p.name == pack) {
            return Err(McliError::new(
                ErrorCode::Environment,
                format!("pack {pack} is not configured"),
            )
            .hint(format!("see `packs` in {SOURCES_FILE} in the mcli home")));
        }
        options.update = Update::Pack(pack);
    }
    let store = Store::new(home.root());
    let system = SystemOrg::load();
    let mut org = match &system {
        Ok(None) => None,
        Ok(Some(system)) => Some(Org {
            about: json!({"name": system.name()}),
            ..Org::default()
        }),
        Err(e) => Some(Org::unusable(e)),
    };
    let required = match &mut org {
        None => Vec::new(),
        Some(org) => {
            let system = system.as_ref().ok().and_then(Option::as_ref);
            required_now(&home, &store, system).unwrap_or_else(|| {
                org.degraded.push("org:require:unknown".into());
                Vec::new()
            })
        }
    };
    let workspace = detect_workspace(&root);
    let report = lock_packs(&store, &config, options, workspace, &required)?;
    if let Some(org) = &mut org {
        org.require(&required, &report.locked);
    }
    let last = format!("lock: {}", lock_path.display());
    Ok(outcome(&report, org.as_ref(), &lock_path, &last, as_json))
}

pub fn init(stack: &str, as_json: bool) -> Result<Outcome, McliError> {
    let root = repository()?;
    let had_lock = root.join("mcli.lock").symlink_metadata().is_ok();
    let workspace = init_stack(&root, stack).map_err(|e| {
        McliError::new(ErrorCode::Path, e.to_string()).hint("nothing existing is overwritten")
    })?;
    let lock = if had_lock { "kept" } else { "created" };
    Ok(Outcome::success(if as_json {
        let about = json!({
            "root": root.to_string_lossy(),
            "stack": stack,
            "lock": lock,
            "languages": workspace.languages,
            "tags": workspace.tags,
        });
        format!("{about}\n")
    } else {
        format!(
            "{}: stack {stack}, mcli.lock {lock}\nfill the lock with `mcli lock`\n",
            root.display()
        )
    }))
}

#[cfg(test)]
mod tests {
    use mcli_packs::{build, bundle_file_name, SigningKey};

    use super::*;

    fn publish(dir: &Path, key: &SigningKey, name: &str, targeting: &str) {
        let source = tempfile::tempdir().unwrap();
        let manifest = format!(
            "apiVersion: mcli/v1\nkind: Pack\nname: {name}\nversion: 1.0.0\n\
             class: platform\n{targeting}"
        );
        std::fs::write(source.path().join("mcli-pack.yaml"), manifest).unwrap();
        let (bundle, _) = build(source.path()).unwrap();
        let bytes = bundle.sign(key, None).unwrap().to_bytes();
        std::fs::write(dir.join(bundle_file_name(name, "1.0.0")), bytes).unwrap();
    }

    fn names(packs: &[LockedPack]) -> Vec<&str> {
        packs.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn detection_cannot_drop_a_required_pack_from_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let key = SigningKey::generate().unwrap();
        let go = "targeting:\n  languages: [go]\n";
        for (name, targeting) in [("any", ""), ("wanted", go), ("other", go)] {
            publish(&repo, &key, name, targeting);
        }
        let packs: Vec<Value> = ["any", "wanted", "other"]
            .iter()
            .map(|name| {
                json!({"name": name, "source": repo.to_str(), "constraint": "^1", "pin": "exact"})
            })
            .collect();
        let trust = json!([{"identity": "t", "key": key.public_key()}]);
        let config: SourcesConfig =
            serde_json::from_value(json!({"packs": packs, "trust": trust})).unwrap();
        let store = Store::new(&dir.path().join("home"));
        let path = dir.path().join("mcli.lock");
        let lock = |required: &[RequiredPack]| {
            let mut options = SyncOptions::new(path.clone(), SystemTime::now());
            options.activate = false;
            let report =
                lock_packs(&store, &config, options, Workspace::default(), required).unwrap();
            let written: Lock = decode(Kind::Lock, &std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(written.packs, report.locked);
            report
        };

        assert_eq!(names(&lock(&[]).locked), ["any"]);
        let required = [RequiredPack {
            name: "wanted".into(),
            min_version: Some("1.0.0".into()),
        }];
        let report = lock(&required);
        assert_eq!(names(&report.locked), ["any", "wanted"]);
        assert!(unmet(&required, &report.locked).is_empty());

        let newer = [RequiredPack {
            name: "wanted".into(),
            min_version: Some("2.0.0".into()),
        }];
        let mut org = Org::default();
        org.require(&newer, &report.locked);
        assert!(org.failed);
        assert_eq!(org.degraded, ["org:require:wanted"]);
    }
}
