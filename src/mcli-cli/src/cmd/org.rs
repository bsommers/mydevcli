//! `mcli org` (ADR 0008). `init`, `build`, `sign` and `verify` are for whoever
//! publishes the organisation bundle, `trust` for the administrator, `status`
//! for anyone. Only the system file grants trust, and no option moves it.

use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use mcli_agent::client;
use mcli_config::{parse_org, OrgDocument};
use mcli_contracts::{decode, Kind, Pack, ServerTransport};
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_packs::{build, bundle_file_name, Bundle, SystemOrg, ORG_MAX_EXPIRY, SYSTEM_FILE};
use rustix::fs::OFlags;
use rustix::io::Errno;
use serde_json::{json, Value};

use crate::cmd::pack::{self, expiry, failed, output, read_bundle};
use crate::cmd::sync::clean;
use crate::cmd::{config, probe};
use crate::{patches, Outcome};

const MANIFEST: &str = "mcli-pack.yaml";
const DOCUMENT: &str = "org-config.yaml";
/// A system file over this is refused by its loader too.
const MAX_SYSTEM_FILE: u64 = 64 * 1024;

const TEMPLATE: &str = r#"# The organisation document (ADR 0008). Every release needs a higher
# `sequence`, and a higher `version` in mcli-pack.yaml. No secrets belong here.
apiVersion: mcli/v1
kind: OrgConfig
sequence: 1
# tags: [payments]
# rules:
#   sec-004: {mode: warn, bypassable: true}
# require_packs:
#   - {name: org-security, min_version: 2.1.0}
# mcp:
#   servers:
#     - id: org/lint
#       transport: {stdio: {command: /opt/org/bin/lint-mcp, args: [], sha256: "sha256:<hex>"}}
#       tools: [{name: run}]   # `mcli org build --probe` records the digest
"#;

#[derive(Subcommand)]
pub enum Action {
    /// Start the source directory of an organisation bundle
    Init {
        dir: PathBuf,
        /// The bundle's pack name, as the system file names it
        #[arg(long, default_value = "org/config")]
        name: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check a source directory and pack it into an unsigned bundle
    Build {
        dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Start each server here and record its tool digests in the document
        #[arg(long)]
        probe: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Sign an organisation bundle in place
    Sign {
        bundle: PathBuf,
        /// A private key from `pack keygen`
        #[arg(long)]
        key: PathBuf,
        /// `30d`, `12h` or a Unix time in seconds; at most 30 days ahead
        #[arg(long, default_value = "30d")]
        expires: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check a bundle as this machine would, against the system file
    Verify {
        bundle: PathBuf,
        /// Check against this system file instead, before it is installed
        #[arg(long)]
        trust: Option<PathBuf>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Show the organisation configuration in force
    Status {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Install the system file that says whom to trust; needs root
    Trust {
        #[arg(long)]
        file: PathBuf,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn run(env: &dyn Env, action: Action) -> Result<Outcome, McliError> {
    match action {
        Action::Init { dir, name, json } => init(&dir, &name, json),
        Action::Build {
            dir,
            out,
            probe,
            json,
        } => build_bundle(env, &dir, &out, probe, json),
        Action::Sign {
            bundle,
            key,
            expires,
            json,
        } => sign(&bundle, &key, &expires, json),
        Action::Verify {
            bundle,
            trust,
            json,
        } => verify(env, &bundle, trust.as_deref(), json),
        Action::Status { json } => status(env, json),
        Action::Trust { file, json } => trust(env, &file, json),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn init(dir: &Path, name: &str, as_json: bool) -> Result<Outcome, McliError> {
    let manifest =
        format!("apiVersion: mcli/v1\nkind: Pack\nname: {name}\nversion: 1.0.0\nclass: org\n");
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-/".contains(c);
    if !name.chars().all(plain) || decode::<Pack>(Kind::Pack, manifest.as_bytes()).is_err() {
        return Err(McliError::new(
            ErrorCode::Environment,
            format!("{name:?} is not a pack name"),
        ));
    }
    fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;
    let files = [(MANIFEST, manifest.as_str()), (DOCUMENT, TEMPLATE)];
    if let Some((taken, _)) = files
        .iter()
        .find(|(file, _)| dir.join(file).symlink_metadata().is_ok())
    {
        return Err(failed(&dir.join(taken), "exists; nothing is overwritten"));
    }
    for (file, text) in files {
        let path = dir.join(file);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| failed(&path, e))?;
    }
    Ok(output(
        as_json,
        json!({"dir": dir.to_string_lossy(), "name": name, "files": [MANIFEST, DOCUMENT]}),
        format!(
            "wrote {MANIFEST} and {DOCUMENT} in {}\n\
             next: edit {DOCUMENT}, then `mcli org build`, `mcli org sign`\n\
             the administrator's system file, for `mcli org trust`:\n\
             bundle: {{name: {name}, source: <directory or https URL>, required: true}}\n\
             trust:\n  - {{identity: <who>, key: \"<public key from mcli pack keygen>\", roles: [org]}}\n",
            dir.display()
        ),
    ))
}

/// The manifest and checked document of an organisation bundle.
fn org_document(path: &Path, bundle: &Bundle) -> Result<(Pack, OrgDocument), McliError> {
    let (pack, document) = bundle
        .org_config()
        .map_err(|e| failed(path, e))?
        .ok_or_else(|| {
            failed(path, "not an organisation bundle (class org)")
                .hint("see `mcli org init`; other packs use `mcli pack`")
        })?;
    let document =
        parse_org(&document).map_err(|e| failed(path, format!("{DOCUMENT}: {}", clean(&e))))?;
    Ok((pack, document))
}

fn build_bundle(
    env: &dyn Env,
    dir: &Path,
    out: &Path,
    record: bool,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let mut text = String::new();
    let probed = match record {
        true => probe::record(env, &dir.join(DOCUMENT))?,
        false => Vec::new(),
    };
    for p in &probed {
        let _ = writeln!(
            text,
            "probed {} {}: {} {}",
            clean(&p.server),
            clean(&p.tool),
            p.digest,
            if p.changed { "recorded" } else { "unchanged" }
        );
    }
    let (bundle, _) = build(dir).map_err(|e| failed(dir, clean(&e.to_string())))?;
    let (pack, document) = org_document(dir, &bundle)?;
    patches::replace(out, &bundle.to_bytes(), 0o644).map_err(|e| failed(out, e))?;
    let digest = bundle.digest();
    let file = bundle_file_name(&pack.name, &pack.version);
    let servers: Vec<&str> = document.servers.iter().map(|s| s.id.as_str()).collect();
    let _ = write!(
        text,
        "wrote {} (unsigned)\n{}@{} sequence {} {digest}\nin a directory source, name it {file}\n",
        out.display(),
        clean(&pack.name),
        clean(&pack.version),
        document.sequence,
    );
    let probed: Vec<Value> = probed
        .iter()
        .map(|p| {
            json!({"server": p.server, "tool": p.tool, "digest": p.digest, "changed": p.changed})
        })
        .collect();
    Ok(output(
        as_json,
        json!({
            "name": pack.name, "version": pack.version, "sequence": document.sequence,
            "digest": digest, "file": out.to_string_lossy(), "source_file_name": file,
            "servers": servers, "probed": probed,
        }),
        text,
    ))
}

/// `pack sign`, for a bundle every machine would accept.
fn sign(path: &Path, key: &Path, expires: &str, as_json: bool) -> Result<Outcome, McliError> {
    let bundle = Bundle::from_bytes(&read_bundle(path)?).map_err(|e| failed(path, e))?;
    org_document(path, &bundle)?;
    let now = unix_now();
    let at = expiry(expires, now)?;
    if at <= now || at > now.saturating_add(ORG_MAX_EXPIRY.as_secs()) {
        return Err(
            McliError::new(ErrorCode::Environment, format!("--expires {expires:?}"))
                .hint("an organisation bundle expires at most 30 days ahead"),
        );
    }
    pack::sign(path, key, Some(expires), as_json)
}

/// Who may have written a file handed to `trust`, which root may be running:
/// root, the caller, or whoever called `sudo`.
fn may_supply(owner: u32, me: u32, sudo: Option<u32>) -> bool {
    owner == 0 || owner == me || (me == 0 && sudo == Some(owner))
}

/// The bytes of a candidate system file. A link is not followed, what is
/// checked is what is read, and a pipe does not block.
fn candidate(env: &dyn Env, path: &Path) -> Result<Vec<u8>, McliError> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)
        .map_err(
            |e| match e.raw_os_error() == Some(Errno::LOOP.raw_os_error()) {
                true => failed(path, "links are not followed"),
                false => failed(path, e),
            },
        )?;
    let meta = file.metadata().map_err(|e| failed(path, e))?;
    if !meta.is_file() {
        return Err(failed(path, "not a regular file"));
    }
    let sudo = env
        .var("SUDO_UID")
        .and_then(|v| v.to_str().and_then(|v| v.parse().ok()));
    let me = rustix::process::geteuid().as_raw();
    if !may_supply(meta.uid(), me, sudo) {
        return Err(failed(
            path,
            "must be owned by root, by you or by the user who ran sudo",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SYSTEM_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| failed(path, e))?;
    Ok(bytes)
}

/// Reads a candidate system file with the loader's checks of content, from a
/// private copy: nothing is installed, and nothing enforced trusts it.
fn draft(env: &dyn Env, path: &Path) -> Result<(Vec<u8>, SystemOrg), McliError> {
    let bytes = candidate(env, path)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("mcli-org-{}-{stamp}", std::process::id()));
    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| failed(&dir, e))?;
    let copy = dir.join("org.yaml");
    let loaded = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&copy)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|e| failed(&copy, e))
        .and_then(|()| {
            let me = rustix::process::geteuid().as_raw();
            SystemOrg::load_from(&dir, Path::new("org.yaml"), me)
                .map_err(|e| failed(path, clean(&e.reason)))
        });
    // Best effort: what stays is a copy of a file the caller already had.
    let _ = fs::remove_file(&copy);
    let _ = fs::remove_dir(&dir);
    let system = loaded?.ok_or_else(|| failed(path, "could not be checked"))?;
    Ok((bytes, system))
}

fn verify(
    env: &dyn Env,
    path: &Path,
    trust: Option<&Path>,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let system = match trust {
        Some(file) => draft(env, file)?.1,
        None => SystemOrg::load()
            .map_err(|e| McliError::new(ErrorCode::Permission, e.to_string()))?
            .ok_or_else(|| {
                McliError::new(
                    ErrorCode::Environment,
                    format!("no system file ({SYSTEM_FILE}), so no key is trusted"),
                )
                .hint("check against a draft with `--trust <org.yaml>`")
            })?,
    };
    let now = SystemTime::now();
    let org = system
        .verify(&read_bundle(path)?, now)
        .map_err(|e| failed(path, clean(&e.to_string())))?;
    let document =
        parse_org(org.config()).map_err(|e| failed(path, format!("{DOCUMENT}: {}", clean(&e))))?;
    let expires = org
        .expires()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let left = org.expires().duration_since(now).map_or(0, |d| d.as_secs());
    let signer = &org.signer().identity;
    Ok(output(
        as_json,
        json!({
            "name": org.name(), "version": org.version().to_string(),
            "sequence": document.sequence, "digest": org.digest(), "signer": signer,
            "expires": expires,
            "servers": document.servers.iter().map(|s| &s.id).collect::<Vec<_>>(),
            "trust": trust.map_or_else(|| SYSTEM_FILE.into(), |p| p.to_string_lossy()),
        }),
        format!(
            "ok {}@{} sequence {} {} signed by {}, expires in {}d {}h\n",
            clean(org.name()),
            org.version(),
            document.sequence,
            org.digest(),
            clean(signer),
            left / 86_400,
            left % 86_400 / 3_600,
        ),
    ))
}

fn trust(env: &dyn Env, file: &Path, as_json: bool) -> Result<Outcome, McliError> {
    // Checked first, so a bad file is reported to whoever wrote it.
    let (bytes, _) = draft(env, file)?;
    if !rustix::process::geteuid().is_root() {
        return Err(McliError::new(
            ErrorCode::Permission,
            format!("the file is valid; installing {SYSTEM_FILE} needs root"),
        )
        .hint(format!("sudo mcli org trust --file {}", file.display())));
    }
    let target = Path::new(SYSTEM_FILE);
    let dir = target.parent().expect("a file in a directory");
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    if !dir.exists() {
        // Whatever the umask, everyone has to be able to read it.
        fs::create_dir_all(dir)
            .and_then(|()| mode(dir, 0o755))
            .map_err(|e| failed(dir, e))?;
    }
    let aside = target.with_extension("yaml.new");
    patches::replace(&aside, &bytes, 0o644)
        .and_then(|()| mode(&aside, 0o644))
        .and_then(|()| fs::rename(&aside, target))
        .map_err(|e| failed(target, e))?;
    let system = SystemOrg::load()
        .map_err(|e| McliError::new(ErrorCode::Permission, format!("installed, but: {e}")))?
        .ok_or_else(|| failed(target, "is not there after installing"))?;
    let ignored: Vec<String> = system
        .rejected()
        .iter()
        .map(|r| format!("{} ({})", clean(&r.identity), r.reason))
        .collect();
    let mut text = format!(
        "installed {SYSTEM_FILE} for {}; run `mcli sync` as each user\n",
        clean(system.name())
    );
    if !ignored.is_empty() {
        let _ = writeln!(text, "ignored trust entries: {}", ignored.join(", "));
    }
    Ok(output(
        as_json,
        json!({"file": SYSTEM_FILE, "name": system.name(), "ignored": ignored}),
        text,
    ))
}

fn status(env: &dyn Env, as_json: bool) -> Result<Outcome, McliError> {
    let system = SystemOrg::load();
    let mut about = json!({
        "system_file": SYSTEM_FILE, "system": null, "error": null, "org": null, "servers": [],
    });
    match &system {
        Ok(None) => {}
        Ok(Some(system)) => {
            about["system"] = json!({
                "name": system.name(), "source": system.source(),
                "required": system.required(),
                "min_version": system.min_version().map(ToString::to_string),
            });
        }
        Err(e) => about["error"] = json!(e.to_string()),
    }
    if !matches!(system, Ok(None)) {
        let home = McliHome::resolve(env)?;
        about["org"] = config::ask(&home, "GET", "/v1/config", b"")?["org"].take();
        let approved = client::org_mcp(&home)
            .map_err(|e| McliError::new(ErrorCode::Unavailable, e.to_string()))?;
        about["servers"] = json!(approved.approved());
    }
    let text = status_text(&about);
    Ok(output(as_json, about, text))
}

fn status_text(about: &Value) -> String {
    let text = |value: &Value| clean(value.as_str().unwrap_or_default());
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut out = String::new();
    let (system, org) = (&about["system"], &about["org"]);
    if system.is_null() && about["error"].is_null() {
        return format!(
            "no system file ({}): no organisation layer\n",
            text(&about["system_file"])
        );
    }
    let _ = writeln!(out, "system file: {}", text(&about["system_file"]));
    if !about["error"].is_null() {
        let _ = writeln!(out, "not usable: {}", text(&about["error"]));
    }
    if !system.is_null() {
        let required = match system["required"].as_bool() {
            Some(true) => "required",
            _ => "optional",
        };
        let _ = writeln!(
            out,
            "bundle: {} from {} ({required})",
            text(&system["name"]),
            text(&system["source"])
        );
    }
    if org.is_null() {
        out.push_str("state: nothing installed is in force; run `mcli sync`\n");
        return out;
    }
    let _ = writeln!(out, "state: {}", text(&org["state"]));
    let bundle = &org["bundle"];
    if !bundle.is_null() {
        let _ = writeln!(
            out,
            "version: {}, sequence {}\ndigest: {}\nsigner: {}\nexpires: {}",
            text(&bundle["version"]),
            bundle["sequence"],
            text(&bundle["digest"]),
            text(&bundle["signer"]),
            text(&bundle["expires"]),
        );
    }
    if !org["error"].is_null() {
        let _ = writeln!(out, "error: {}", text(&org["error"]));
    }
    for pack in list(&org["require_packs"]) {
        let floor = match pack["min_version"].as_str() {
            Some(v) => format!(" >={}", clean(v)),
            None => String::new(),
        };
        let _ = writeln!(out, "required pack: {}{floor}", text(&pack["name"]));
    }
    for name in list(&org["missing_packs"]) {
        let _ = writeln!(out, "missing pack: {}", text(&name));
    }
    let servers = list(&about["servers"]);
    if servers.is_empty() {
        out.push_str("approved servers: none\n");
    }
    for server in servers {
        let transport = serde_json::from_value(server["transport"].clone());
        let at = match transport {
            Ok(ServerTransport::Stdio { command, .. }) => command,
            Ok(ServerTransport::Http { url }) => url,
            Err(_) => String::new(),
        };
        let tools: Vec<String> = list(&server["tools"])
            .iter()
            .map(|t| text(&t["name"]))
            .collect();
        let _ = writeln!(
            out,
            "approved server: {} at {}: {}",
            text(&server["id"]),
            clean(&at),
            tools.join(", ")
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_root_the_caller_or_the_sudo_caller_may_supply_the_file() {
        assert!(may_supply(0, 1000, None));
        assert!(may_supply(1000, 1000, None));
        assert!(may_supply(1000, 0, Some(1000)));
        assert!(!may_supply(1001, 0, Some(1000)));
        assert!(!may_supply(1001, 0, None));
        // `SUDO_UID` means nothing to anyone but root.
        assert!(!may_supply(1001, 1000, Some(1001)));
    }

    #[test]
    fn status_shows_the_bundle_and_the_approved_servers() {
        let about = json!({
            "system_file": SYSTEM_FILE, "error": null,
            "system": {"name": "org/config", "source": "/srv/org", "required": true},
            "org": {
                "state": "ok", "error": null,
                "bundle": {"version": "1.2.0", "sequence": 17, "digest": "sha256:ab",
                    "signer": "admin\u{1b}[31m", "expires": "2027-01-01T00:00:00Z"},
                "require_packs": [{"name": "org-security", "min_version": "2.1.0"}],
                "missing_packs": ["org-security"],
            },
            "servers": [{"id": "org/lint", "tools": [{"name": "run"}],
                "transport": {"http": {"url": "https://forge.example.com/mcp"}}}],
        });
        let text = status_text(&about);
        for line in [
            "bundle: org/config from /srv/org (required)",
            "version: 1.2.0, sequence 17",
            "expires: 2027-01-01T00:00:00Z",
            "required pack: org-security >=2.1.0",
            "missing pack: org-security",
            "approved server: org/lint at https://forge.example.com/mcp: run",
        ] {
            assert!(text.contains(line), "{line}: {text}");
        }
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }
}
