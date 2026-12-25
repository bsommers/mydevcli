//! Checks that a pack, capability manifest or telemetry event meets the contract.
//! Exit 0 conforms, 1 has findings, 2 could not be checked.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::SystemTime;

use clap::{Parser, Subcommand};
use mcli_contracts::{inspect, read_limited, Fault, Kind, Registry};
use mcli_packs::{build, compose, SigningKey, TrustEntry, TrustRoot, VerifiedPack};
use serde_json::{json, Value};

const PACK_FILE: &str = "mcli-pack.yaml";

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
        Ok(snapshot) => mcli_engine::validate(&snapshot)
            .into_iter()
            .map(|bad| fault(format!("/rules/{}", bad.rule_id), bad.message))
            .collect(),
        Err(why) => vec![fault(String::new(), why)],
    }
}
