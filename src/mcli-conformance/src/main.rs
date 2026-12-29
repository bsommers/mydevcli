//! Checks that a pack, capability manifest or telemetry event meets the contract.
//! Exit 0 conforms, 1 has findings, 2 could not be checked.

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use clap::{Parser, Subcommand};
use mcli_contracts::{
    inspect, read_limited, Actor, Fault, HookEvalRequest, Kind, Payload, Registry, Trigger,
};
use mcli_engine::golden::{self, Case};
use mcli_packs::{build, compose, SigningKey, TrustEntry, TrustRoot, VerifiedPack};
use serde_json::{json, Value};

const PACK_FILE: &str = "mcli-pack.yaml";
/// Optional. Cases the pack's rules are timed and checked against (06-TC-11).
const GOLDEN_FILE: &str = "golden.json";
/// A release build must keep the p95 of one evaluation under 10 ms. An
/// unoptimised build is several times slower and only catches gross faults.
const P95_BUDGET: Duration = Duration::from_millis(if cfg!(debug_assertions) { 200 } else { 10 });
const GOLDEN_ITERATIONS: usize = 50;
const MAX_CASES: usize = 200;

#[derive(Parser)]
#[command(version)]
struct Args {
    /// Print findings as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// A pack directory holding mcli-pack.yaml.
    #[command(name = "validate-pack")]
    Pack { dir: PathBuf },
    /// A capability manifest.
    #[command(name = "validate-plugin")]
    Plugin { manifest: PathBuf },
    /// One telemetry envelope.
    #[command(name = "validate-telemetry")]
    Telemetry { event: PathBuf },
}

fn main() -> ExitCode {
    let args = Args::parse();
    let checked = match &args.command {
        Command::Pack { dir } => validate_pack(dir),
        Command::Plugin { manifest } => validate(Kind::Manifest, manifest),
        Command::Telemetry { event } => validate(Kind::Telemetry, event),
    };
    let faults = match checked {
        Ok(faults) => faults,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    if args.json {
        let list: Vec<Value> = faults
            .iter()
            .map(|f| json!({"field": f.field, "message": f.message}))
            .collect();
        println!(
            "{}",
            json!({"conforms": faults.is_empty(), "findings": list})
        );
    } else if faults.is_empty() {
        println!("ok");
    } else {
        // Messages quote the input, so keep control characters off the terminal.
        for f in &faults {
            println!("{}", f.to_string().replace(char::is_control, "?"));
        }
    }
    ExitCode::from(u8::from(!faults.is_empty()))
}

fn validate(kind: Kind, path: &Path) -> Result<Vec<Fault>, String> {
    let bytes = read_limited(path).map_err(|e| e.message)?;
    let (document, mut faults) = inspect(kind, &bytes);
    if let Some(document) = document {
        faults.extend(Registry::builtin().check_document(kind, &document));
    }
    Ok(faults)
}

fn validate_pack(dir: &Path) -> Result<Vec<Fault>, String> {
    let root = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = root.join(PACK_FILE);
    if !manifest.is_file() {
        return Ok(vec![Fault {
            field: String::new(),
            message: format!("{PACK_FILE} not found"),
        }]);
    }
    let bytes = read_limited(&manifest).map_err(|e| e.message)?;
    let (document, mut faults) = inspect(Kind::Pack, &bytes);
    let Some(pack) = document else {
        return Ok(faults);
    };
    faults.extend(Registry::builtin().check_document(Kind::Pack, &pack));
    if pack["class"] == "org" {
        faults.push(Fault {
            field: "/class".into(),
            message: "an organisation source: check it with `mcli org build`, \
                      and a bundle with `mcli org verify`"
                .into(),
        });
        return Ok(faults);
    }
    for (list, keys) in [
        ("rules", ["source", "remediation"]),
        ("patterns", ["params", "files"]),
    ] {
        for (i, item) in pack[list].as_array().into_iter().flatten().enumerate() {
            for key in keys {
                let field = format!("/{list}/{i}/{key}");
                let Some(name) = item[key].as_str() else {
                    continue;
                };
                // Already reported as escaping the pack.
                if faults.iter().any(|f| f.field == field) {
                    continue;
                }
                let inside = root
                    .join(name)
                    .canonicalize()
                    .is_ok_and(|p| p.starts_with(&root));
                if !inside {
                    faults.push(Fault {
                        field,
                        message: format!("{name:?} is missing or outside the pack"),
                    });
                }
            }
        }
    }
    if faults.is_empty() {
        faults.extend(compile_rules(&root));
    }
    Ok(faults)
}

/// Every rule must compile as the daemon would compile it. Only verified packs
/// compose, so the pack is signed with a key that lives for this call.
fn compile_rules(root: &Path) -> Vec<Fault> {
    let fault = |field: String, message: String| Fault { field, message };
    let snapshot = build(root)
        .map_err(|e| e.to_string())
        .and_then(|(bundle, _)| {
            let key = SigningKey::generate().map_err(|e| e.to_string())?;
            let trust = TrustRoot {
                entries: vec![TrustEntry {
                    identity: "validate-pack".into(),
                    issuer: None,
                    key: Some(key.public_key()),
                    roles: vec![mcli_packs::Role::Packs],
                }],
            };
            let bytes = bundle
                .sign(&key, None)
                .map_err(|e| e.to_string())?
                .to_bytes();
            let pack = VerifiedPack::verify(&bytes, &trust, SystemTime::now())
                .map_err(|e| e.to_string())?;
            Ok(compose(&[pack]).0)
        });
    match snapshot {
        Ok(snapshot) => {
            let mut faults: Vec<Fault> = mcli_engine::validate(&snapshot)
                .into_iter()
                .map(|bad| fault(format!("/rules/{}", bad.rule_id), bad.message))
                .collect();
            if faults.is_empty() {
                faults.extend(golden_gate(root, snapshot));
            }
            faults
        }
        Err(why) => vec![fault(String::new(), why)],
    }
}

/// The latency gate (06-TC-11). A pack with a `golden.json`, an object
/// `{"cases": [{"name", "path", "file", "expect"}]}`, is run against its own
/// rules: `file` is a file inside the pack whose text is written to `path` in a
/// workspace, and `expect` lists the ids of the rules that must report. Every
/// case must report exactly those, none degraded, and the p95 must meet the
/// budget. A pack without the file has nothing to time.
fn golden_gate(root: &Path, snapshot: mcli_domain::policy::PolicySnapshot) -> Vec<Fault> {
    let fault = |field: &str, message: String| {
        vec![Fault {
            field: field.into(),
            message,
        }]
    };
    let file = root.join(GOLDEN_FILE);
    if !file.exists() {
        return Vec::new();
    }
    let cases = match golden_cases(root, &file) {
        Ok(cases) => cases,
        Err(why) => return fault(&format!("/{GOLDEN_FILE}"), why),
    };
    let report = golden::run(Arc::new(snapshot), &cases, GOLDEN_ITERATIONS);
    let mut faults: Vec<Fault> = report
        .failures
        .iter()
        .flat_map(|f| fault(&format!("/{GOLDEN_FILE}"), f.clone()))
        .collect();
    if report.p95 >= P95_BUDGET {
        faults.extend(fault(
            &format!("/{GOLDEN_FILE}"),
            format!(
                "p95 {:?} over {} samples is not under {:?}",
                report.p95, report.samples, P95_BUDGET
            ),
        ));
    }
    faults
}

fn golden_cases(root: &Path, file: &Path) -> Result<Vec<Case>, String> {
    let bytes = read_limited(file).map_err(|e| e.message)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|e| format!("not JSON: {e}"))?;
    let list = document["cases"]
        .as_array()
        .filter(|l| !l.is_empty() && l.len() <= MAX_CASES)
        .ok_or_else(|| format!("`cases` must hold 1 to {MAX_CASES} cases"))?;
    let mut cases = Vec::new();
    for (i, item) in list.iter().enumerate() {
        let text = |key: &str| {
            item[key]
                .as_str()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("case {i}: `{key}` must be a non-empty string"))
        };
        let (name, path, source) = (text("name")?, text("path")?, text("file")?);
        let plain = |p: &str| {
            Path::new(p)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        };
        if !plain(path) {
            return Err(format!(
                "case {i}: `path` must be a relative path without `..`"
            ));
        }
        let content = root
            .join(source)
            .canonicalize()
            .ok()
            .filter(|p| p.starts_with(root))
            .ok_or_else(|| format!("case {i}: {source:?} is missing or outside the pack"))?;
        let content = String::from_utf8(read_limited(&content).map_err(|e| e.message)?)
            .map_err(|_| format!("case {i}: {source:?} is not text"))?;
        let mut expect: Vec<String> = item["expect"]
            .as_array()
            .ok_or_else(|| format!("case {i}: `expect` must be a list of rule ids"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("case {i}: `expect` holds only strings"))
            })
            .collect::<Result<_, _>>()?;
        expect.sort();
        expect.dedup();
        cases.push(Case {
            name: name.into(),
            request: write_request(path, &content),
            expect,
        });
    }
    Ok(cases)
}

fn write_request(path: &str, content: &str) -> HookEvalRequest {
    HookEvalRequest {
        api_version: "v1".into(),
        request_id: "golden".into(),
        trace_id: "0123456789abcdef0123456789abcdef".into(),
        trigger: Trigger::PreToolUse,
        workspace_root: "/work/golden".into(),
        actor: Actor {
            surface: "claude-code".into(),
            surface_version: "golden".into(),
            session_id: None,
        },
        payload: Payload::FileWrite {
            path: path.into(),
            content: content.into(),
        },
    }
}
