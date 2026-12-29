//! The local key: identities are hashed with it and the queue is sealed with it.
//!
//! There is no keychain adapter yet, so it lives in a 0600 file and the health
//! report says so.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use mcli_core::{ErrorCode, McliError};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

const SECRET_LEN: usize = 32;

pub struct Keys {
    id: hmac::Key,
    seal: LessSafeKey,
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // Without randomness there are no safe nonces or ids to hand out.
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system random source works");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Up to 32 random bytes in hex.
pub(crate) fn random_hex(len: usize) -> String {
    hex(&random::<32>()[..len])
}

pub(crate) fn random_fraction() -> f64 {
    f64::from(u32::from_le_bytes(random::<4>())) / f64::from(u32::MAX)
}

fn failed(path: &Path, why: impl std::fmt::Display) -> McliError {
    McliError::new(
        ErrorCode::Permission,
        format!("telemetry key {}: {why}", path.display()),
    )
}

impl Keys {
    fn from_secret(secret: &[u8]) -> Self {
        let master = hmac::Key::new(hmac::HMAC_SHA256, secret);
        let id = hmac::sign(&master, b"mcli.id.v1");
        let seal = hmac::sign(&master, b"mcli.wal.v1");
        Self {
            id: hmac::Key::new(hmac::HMAC_SHA256, id.as_ref()),
            seal: LessSafeKey::new(
                UnboundKey::new(&CHACHA20_POLY1305, seal.as_ref()).expect("32-byte key"),
            ),
        }
    }

    /// `None` if there is no key yet. Refuses one that others could read.
    pub fn load(path: &Path) -> Result<Option<Self>, McliError> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failed(path, e)),
        };
        if !meta.is_file() {
            return Err(failed(path, "is not a regular file"));
        }
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(failed(path, "must be yours alone (mode 0600)"));
        }
        let secret = fs::read(path).map_err(|e| failed(path, e))?;
        if secret.len() != SECRET_LEN {
            return Err(failed(path, "is not a key"));
        }
        Ok(Some(Self::from_secret(&secret)))
    }

    pub fn load_or_create(path: &Path) -> Result<Self, McliError> {
        if let Some(keys) = Self::load(path)? {
            return Ok(keys);
        }
        // Written aside and linked into place, so a reader never sees half a
        // key and the first writer wins.
        let aside = path.with_extension(random_hex(8));
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&aside)
            .and_then(|mut f| f.write_all(&random::<SECRET_LEN>()))
            .and_then(|()| match fs::hard_link(&aside, path) {
                Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
                _ => Ok(()),
            });
        let _ = fs::remove_file(&aside);
        written.map_err(|e| failed(path, e))?;
        Self::load(path)?.ok_or_else(|| failed(path, "vanished"))
    }

    /// The entity id of a file version: a keyed hash of its git blob id.
    pub fn file_iri(&self, blob_id: &str) -> String {
        let id = blob_id.to_ascii_lowercase();
        format!("urn:mcli:file:{}", self.hash("file", id.as_bytes()))
    }

    /// The id of a workspace: a keyed hash of its root, the one events carry.
    pub fn repo_id(&self, workspace_root: &str) -> String {
        self.hash("repo", workspace_root.as_bytes())
    }

    /// HMAC-SHA256 under the local key, separated by `label`.
    pub(crate) fn hash(&self, label: &str, data: &[u8]) -> String {
        let mut context = hmac::Context::with_key(&self.id);
        context.update(label.as_bytes());
        context.update(&[0]);
        context.update(data);
        hex(context.sign().as_ref())
    }

    /// Nonce, then ciphertext and tag.
    pub(crate) fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let nonce = random::<NONCE_LEN>();
        let mut body = plain.to_vec();
        self.seal
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut body)
            .expect("an event is far below the cipher's limit");
        let mut sealed = nonce.to_vec();
        sealed.append(&mut body);
        sealed
    }

    pub(crate) fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, body) = sealed.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut body = body.to_vec();
        let plain = self
            .seal
            .open_in_place(nonce, Aad::empty(), &mut body)
            .ok()?;
        Some(plain.to_vec())
    }
}
