//! `mcli pack` (plan 07): build, sign and verify bundles.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use mcli_contracts::read_limited;
use mcli_core::{Env, ErrorCode, McliError, McliHome};
use mcli_packs::{build, bundle_file_name, Bundle, SigningKey, VerifiedPack, MAX_BUNDLE_BYTES};
use serde_json::{json, Value};

use crate::cmd::sync::sources;
use crate::{patches, Outcome};

#[derive(Subcommand)]
pub enum Action {
    /// Pack a directory into an unsigned bundle
    Build {
        dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Make a signing key; prints the public key to trust
    Keygen {
        /// Where to write the private key; never overwritten
        #[arg(long)]
        out: PathBuf,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Sign a bundle in place
    Sign {
        bundle: PathBuf,
        /// A private key from `pack keygen`
        #[arg(long)]
        key: PathBuf,
        /// `90d`, `12h` or a Unix time in seconds; default: never
        #[arg(long)]
        expires: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check a bundle against the trust in the mcli home
    Verify {
        bundle: PathBuf,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

pub(super) fn failed(path: &Path, why: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, format!("{}: {why}", path.display()))
}

pub(super) fn read_bundle(path: &Path) -> Result<Vec<u8>, McliError> {
    // Opening a pipe would block.
    if !fs::metadata(path).map_err(|e| failed(path, e))?.is_file() {
        return Err(failed(path, "not a regular file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_BUNDLE_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| failed(path, e))?;
    Ok(bytes)
}

pub(super) fn output(as_json: bool, about: Value, text: String) -> Outcome {
    Outcome::success(if as_json { format!("{about}\n") } else { text })
}

fn build_bundle(dir: &Path, out: &Path, as_json: bool) -> Result<Outcome, McliError> {
    let (bundle, pack) = build(dir)
        .map_err(|e| failed(dir, e).hint("check it with `mcli-conformance validate-pack`"))?;
    patches::replace(out, &bundle.to_bytes(), 0o644).map_err(|e| failed(out, e))?;
    let digest = bundle.digest();
    let file = bundle_file_name(&pack.name, &pack.version);
    Ok(output(
        as_json,
        json!({
            "name": pack.name, "version": pack.version, "digest": digest,
            "file": out.to_string_lossy(), "source_file_name": file,
        }),
        format!(
            "wrote {} (unsigned)\n{}@{} {digest}\nin a directory source, name it {file}\n",
            out.display(),
            pack.name,
            pack.version,
        ),
    ))
}

fn keygen(out: &Path, as_json: bool) -> Result<Outcome, McliError> {
    let key = SigningKey::generate().map_err(|e| failed(out, e))?;
    // `create_new` refuses any existing name, a symlink included.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .map_err(|e| failed(out, e).hint("choose a new file; keys are never overwritten"))?;
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .and_then(|()| file.write_all(key.to_pem().as_bytes()))
        .and_then(|()| file.sync_all())
        .map_err(|e| failed(out, e))?;
    let public = key.public_key();
    Ok(output(
        as_json,
        json!({"file": out.to_string_lossy(), "public_key": public}),
        format!(
            "private key: {}\npublic key: {public}\ntrust it under `trust` in mcli-sources.yaml\n",
            out.display()
        ),
    ))
}

/// Unix seconds for `--expires`.
pub(super) fn expiry(text: &str, now: u64) -> Result<u64, McliError> {
    let number = |n: &str| n.parse::<u64>().ok();
    let after = |n: &str, unit: u64| number(n)?.checked_mul(unit)?.checked_add(now);
    let at = if let Some(days) = text.strip_suffix('d') {
        after(days, 86_400)
    } else if let Some(hours) = text.strip_suffix('h') {
        after(hours, 3_600)
    } else {
        number(text)
    };
    at.ok_or_else(|| {
        McliError::new(ErrorCode::Environment, format!("--expires {text:?}"))
            .hint("use `90d`, `12h` or a Unix time in seconds")
    })
}

pub(super) fn sign(
    path: &Path,
    key: &Path,
    expires: Option<&str>,
    as_json: bool,
) -> Result<Outcome, McliError> {
    let meta = fs::metadata(key).map_err(|e| failed(key, e))?;
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(McliError::new(
            ErrorCode::Permission,
            format!("{}: others can read this private key", key.display()),
        )
        .hint(format!("chmod 600 {}", key.display())));
    }
    let pem = read_limited(key).map_err(|e| failed(key, e.message))?;
    let signer = SigningKey::from_pem(&String::from_utf8_lossy(&pem))
        .map_err(|e| failed(key, e).hint("make one with `mcli pack keygen`"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let expires = expires.map(|e| expiry(e, now)).transpose()?;
    let bundle = Bundle::from_bytes(&read_bundle(path)?)
        .map_err(|e| failed(path, e))?
        .sign(&signer, expires)
        .map_err(|e| failed(path, e))?;
    patches::replace(path, &bundle.to_bytes(), 0o644).map_err(|e| failed(path, e))?;
    let digest = bundle.digest();
    Ok(output(
        as_json,
        json!({
            "file": path.to_string_lossy(), "digest": digest,
            "public_key": signer.public_key(), "expires": expires,
        }),
        format!("signed {} {digest}\n", path.display()),
    ))
}

fn verify(env: &dyn Env, path: &Path, as_json: bool) -> Result<Outcome, McliError> {
    let bytes = read_bundle(path)?;
    let org = Bundle::from_bytes(&bytes).and_then(|b| b.org_config());
    if matches!(org, Ok(Some(_))) {
        return Err(failed(
            path,
            "an organisation bundle, which pack trust never verifies: it needs a key with the `org` role",
        )
        .hint("use `mcli org verify`"));
    }
    let trust = sources(&McliHome::resolve(env)?)?.trust_root();
    let pack = VerifiedPack::verify(&bytes, &trust, SystemTime::now())
        .map_err(|e| failed(path, e).hint("check `trust` in mcli-sources.yaml"))?;
    let signer = &pack.signer().identity;
    Ok(output(
        as_json,
        json!({
            "name": pack.manifest().name, "version": pack.manifest().version,
            "digest": pack.digest(), "signer": signer,
        }),
        format!("ok {} {} signed by {signer}\n", pack.id(), pack.digest()),
    ))
}

pub fn run(env: &dyn Env, action: Action) -> Result<Outcome, McliError> {
    match action {
        Action::Build { dir, out, json } => build_bundle(&dir, &out, json),
        Action::Keygen { out, json } => keygen(&out, json),
        Action::Sign {
            bundle,
            key,
            expires,
            json,
        } => sign(&bundle, &key, expires.as_deref(), json),
        Action::Verify { bundle, json } => verify(env, &bundle, json),
    }
}
