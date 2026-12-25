//! Ed25519 signatures over a statement naming a pack and its archive digest
//! (ADR 0002). A [`VerifiedPack`] can only be made here, so nothing unverified
//! reaches composition (G4).

use std::collections::BTreeMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use mcli_contracts::{Pack, PackClass};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};

use crate::bundle::{self, hex, unhex, Bundle, Signature};
use crate::config::TrustRoot;
use crate::prov;

const ALGORITHM: &str = "ed25519";
/// Separates pack signatures from anything else the same key signs.
const CONTEXT: &[u8] = b"mcli-pack-signature-v1\n";
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Statement {
    name: String,
    version: String,
    digest: String,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expires: Option<u64>,
}

#[derive(Debug)]
pub struct KeyError(String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

fn pem_body(text: &str, label: &str) -> Option<Vec<u8>> {
    let body = text
        .trim()
        .strip_prefix(&format!("-----BEGIN {label}-----"))?
        .strip_suffix(&format!("-----END {label}-----"))?;
    let body: String = body.split_whitespace().collect();
    BASE64.decode(body).ok()
}

/// `ed25519:<64 hex digits>`, or a PEM `PUBLIC KEY` holding an Ed25519 key.
pub(crate) fn public_key_bytes(text: &str) -> Option<Vec<u8>> {
    let key = match text.trim().strip_prefix("ed25519:") {
        Some(digits) => unhex(digits)?,
        None => pem_body(text, "PUBLIC KEY")?
            .strip_prefix(&SPKI_PREFIX[..])?
            .to_vec(),
    };
    (key.len() == 32).then_some(key)
}

/// A private key, as PEM PKCS#8 (`openssl genpkey -algorithm ed25519`).
pub struct SigningKey {
    pair: Ed25519KeyPair,
    pkcs8: Vec<u8>,
}

impl SigningKey {
    pub fn generate() -> Result<Self, KeyError> {
        let random = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random)
            .map_err(|_| KeyError("cannot generate a key".into()))?;
        Self::from_pkcs8(pkcs8.as_ref().to_vec())
    }

    fn from_pkcs8(pkcs8: Vec<u8>) -> Result<Self, KeyError> {
        let pair = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&pkcs8)
            .map_err(|e| KeyError(format!("not an Ed25519 PKCS#8 key: {e}")))?;
        Ok(Self { pair, pkcs8 })
    }

    pub fn from_pem(text: &str) -> Result<Self, KeyError> {
        let der = pem_body(text, "PRIVATE KEY")
            .ok_or_else(|| KeyError("not a PEM private key".into()))?;
        Self::from_pkcs8(der)
    }

    /// The secret. The caller writes it with mode 0600.
    pub fn to_pem(&self) -> String {
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            BASE64.encode(&self.pkcs8)
        )
    }

    /// The form a trust root's `key` takes.
    pub fn public_key(&self) -> String {
        format!("ed25519:{}", hex(self.pair.public_key().as_ref()))
    }
}

#[derive(Debug)]
pub struct SignError(pub String);

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignError {}

impl Bundle {
    /// Signs, taking name and version from the manifest inside.
    pub fn sign(self, key: &SigningKey, expires: Option<u64>) -> Result<Bundle, SignError> {
        let files = bundle::unpack(&self.archive).map_err(SignError)?;
        let pack = bundle::manifest(&files).map_err(SignError)?;
        self.sign_as(key, &pack.name, &pack.version, expires)
    }

    /// Signs a statement without reading the archive. Verification still
    /// requires the manifest to match it.
    pub fn sign_as(
        mut self,
        key: &SigningKey,
        name: &str,
        version: &str,
        expires: Option<u64>,
    ) -> Result<Bundle, SignError> {
        let payload = serde_json::to_string(&Statement {
            name: name.into(),
            version: version.into(),
            digest: self.digest(),
            expires,
        })
        .map_err(|e| SignError(e.to_string()))?;
        let signature = key.pair.sign(&[CONTEXT, payload.as_bytes()].concat());
        self.signature = Some(Signature {
            algorithm: ALGORITHM.into(),
            payload,
            signature: hex(signature.as_ref()),
        });
        Ok(self)
    }
}

/// Who signed a pack: the identity of the trust root whose key matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    pub identity: String,
    /// `ed25519:<hex>`.
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    Malformed(String),
    Unsigned,
    Untrusted(String),
    /// The signature is for another archive.
    Digest,
    Expired,
    /// The key may not sign a bundle of this class.
    Role(String),
    Archive(String),
    /// The signed statement and the manifest disagree.
    Manifest(String),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "malformed bundle: {why}"),
            Self::Unsigned => f.write_str("the bundle is not signed"),
            Self::Untrusted(why) => write!(f, "no trusted signature: {why}"),
            Self::Digest => f.write_str("the archive is not the one that was signed"),
            Self::Expired => f.write_str("the signature has expired"),
            Self::Role(why) => write!(f, "wrong role: {why}"),
            Self::Archive(why) => write!(f, "rejected archive: {why}"),
            Self::Manifest(why) => write!(f, "rejected manifest: {why}"),
        }
    }
}

impl std::error::Error for VerifyError {}

pub trait Verifier {
    fn verify(&self, b: &Bundle, trust: &TrustRoot) -> Result<Signer, VerifyError>;
}

/// Offline verification against public keys, as of `now`.
pub struct Ed25519Verifier {
    pub now: SystemTime,
}

fn unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The signer among `keys` of `(identity, public key)`, or `None`. Checks the
/// signature and the digest, but not the expiry or what the key may sign.
pub(crate) fn check<'a>(
    b: &Bundle,
    keys: impl IntoIterator<Item = (&'a str, Vec<u8>)>,
) -> Result<Option<(Signer, Statement)>, VerifyError> {
    let envelope = b.signature.as_ref().ok_or(VerifyError::Unsigned)?;
    if envelope.algorithm != ALGORITHM {
        return Err(VerifyError::Untrusted(format!(
            "algorithm {:?} is not supported",
            envelope.algorithm
        )));
    }
    let signature = unhex(&envelope.signature)
        .ok_or_else(|| VerifyError::Malformed("signature is not hex".into()))?;
    let message = [CONTEXT, envelope.payload.as_bytes()].concat();
    let signer = keys.into_iter().find_map(|(identity, key)| {
        UnparsedPublicKey::new(&ED25519, &key)
            .verify(&message, &signature)
            .is_ok()
            .then(|| Signer {
                identity: identity.to_string(),
                key: format!("ed25519:{}", hex(&key)),
            })
    });
    let Some(signer) = signer else {
        return Ok(None);
    };
    let statement: Statement = serde_json::from_str(&envelope.payload)
        .map_err(|e| VerifyError::Malformed(format!("statement: {e}")))?;
    if statement.digest != b.digest() {
        return Err(VerifyError::Digest);
    }
    Ok(Some((signer, statement)))
}

const ORG_NEEDS_ROLE: &str = "a pack of class org needs a key with the `org` role";

/// [`check`] against pack trust.
fn check_packs(b: &Bundle, trust: &TrustRoot) -> Result<(Signer, Statement), VerifyError> {
    if let Some(found) = check(b, trust.usable())? {
        return Ok(found);
    }
    let mut why = "no configured key made this signature".to_string();
    let rejected: Vec<String> = trust
        .rejected()
        .iter()
        .map(|r| format!("{} ({})", r.identity, r.reason))
        .collect();
    if !rejected.is_empty() {
        why += &format!("; rejected trust entries: {}", rejected.join(", "));
    }
    // Pack trust never grants `org`, so say what an org bundle would need.
    if bundle::unpack(&b.archive)
        .and_then(|files| bundle::manifest(&files))
        .is_ok_and(|m| m.class == PackClass::Org)
    {
        return Err(VerifyError::Role(format!("{ORG_NEEDS_ROLE}; {why}")));
    }
    Err(VerifyError::Untrusted(why))
}

fn refuse_org(class: PackClass) -> Result<(), VerifyError> {
    match class {
        PackClass::Org => Err(VerifyError::Role(format!(
            "{ORG_NEEDS_ROLE}, which only {} grants",
            crate::SYSTEM_FILE
        ))),
        _ => Ok(()),
    }
}

impl Verifier for Ed25519Verifier {
    fn verify(&self, b: &Bundle, trust: &TrustRoot) -> Result<Signer, VerifyError> {
        let (signer, statement) = check_packs(b, trust)?;
        let files = bundle::unpack(&b.archive).map_err(VerifyError::Archive)?;
        refuse_org(
            bundle::manifest(&files)
                .map_err(VerifyError::Manifest)?
                .class,
        )?;
        if statement.expires.is_some_and(|at| unix(self.now) >= at) {
            return Err(VerifyError::Expired);
        }
        Ok(signer)
    }
}

/// A pack whose signature, digest and contents have been checked.
#[derive(Debug, Clone)]
pub struct VerifiedPack {
    manifest: Pack,
    files: BTreeMap<String, Vec<u8>>,
    provenance: Vec<serde_json::Value>,
    digest: String,
    signer: Signer,
    expired: bool,
}

impl VerifiedPack {
    /// Everything a new activation requires, including an unexpired signature.
    pub fn verify(bytes: &[u8], trust: &TrustRoot, now: SystemTime) -> Result<Self, VerifyError> {
        let pack = Self::verify_installed(bytes, trust, now)?;
        match pack.expired {
            true => Err(VerifyError::Expired),
            false => Ok(pack),
        }
    }

    /// As `verify`, but an expired signature only marks the pack: dropping an
    /// active pack because it aged would loosen the policy.
    pub(crate) fn verify_installed(
        bytes: &[u8],
        trust: &TrustRoot,
        now: SystemTime,
    ) -> Result<Self, VerifyError> {
        let b = Bundle::from_bytes(bytes).map_err(VerifyError::Malformed)?;
        let (signer, statement) = check_packs(&b, trust)?;
        let pack = Self::assemble(&b, signer, statement, now)?;
        refuse_org(pack.manifest.class)?;
        Ok(pack)
    }

    /// The contents of a bundle whose signature [`check`] accepted. The caller
    /// decides whether the key may sign this class.
    pub(crate) fn assemble(
        b: &Bundle,
        signer: Signer,
        statement: Statement,
        now: SystemTime,
    ) -> Result<Self, VerifyError> {
        let files = bundle::unpack(&b.archive).map_err(VerifyError::Archive)?;
        let manifest = bundle::manifest(&files).map_err(VerifyError::Manifest)?;
        if (&manifest.name, &manifest.version) != (&statement.name, &statement.version) {
            return Err(VerifyError::Manifest(format!(
                "signed as {}@{}, contains {}@{}",
                statement.name, statement.version, manifest.name, manifest.version
            )));
        }
        let provenance = prov::read(&manifest, &files)
            .map_err(|why| VerifyError::Archive(format!("{}: {why}", prov::PROV)))?;
        Ok(Self {
            manifest,
            files,
            provenance,
            digest: statement.digest,
            signer,
            expired: statement.expires.is_some_and(|at| unix(now) >= at),
        })
    }

    pub fn manifest(&self) -> &Pack {
        &self.manifest
    }
    /// The pack's files by relative path.
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }
    /// The pack's PROV-O nodes: the verified build graph, if it shipped one,
    /// and the node tying the signed digest to the pack.
    pub fn provenance(&self) -> Vec<serde_json::Value> {
        let mut nodes = self.provenance.clone();
        nodes.push(prov::digest_node(&self.manifest, &self.digest));
        nodes
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn signer(&self) -> &Signer {
        &self.signer
    }
    pub(crate) fn expired(&self) -> bool {
        self.expired
    }
    /// `name@version`.
    pub fn id(&self) -> String {
        format!("{}@{}", self.manifest.name, self.manifest.version)
    }
}
