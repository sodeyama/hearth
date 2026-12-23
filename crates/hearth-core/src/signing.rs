//! Ed25519 signatures over domain-separated, length-prefixed payloads.

use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use thiserror::Error;

/// Prefix of every textual key and signature.
const SCHEME: &str = "ed25519:";

/// Why a key or signature was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SignatureError {
    #[error("malformed key; expected 'ed25519:' followed by 64 hex digits")]
    MalformedKey,
    #[error("malformed signature; expected 'ed25519:' followed by 128 hex digits")]
    MalformedSignature,
    #[error("signature does not match")]
    Mismatch,
}

/// Bytes to sign, built so that no two messages share an encoding.
///
/// Every field, starting with the domain tag, is preceded by its length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningPayload(Vec<u8>);

impl SigningPayload {
    /// Start a payload for one kind of message, such as `hearth/receipt/v1`.
    #[must_use]
    pub fn new(domain: &str) -> Self {
        Self(Vec::new()).field(domain)
    }

    /// Append a field.
    #[must_use]
    pub fn field(mut self, value: impl AsRef<[u8]>) -> Self {
        let value = value.as_ref();
        self.0.extend((value.len() as u64).to_be_bytes());
        self.0.extend(value);
        self
    }

    /// The encoded payload, for deriving content-based identifiers.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// A member's private signing key.
#[derive(Clone)]
pub struct SecretKey(SigningKey);

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey({})", self.public_key())
    }
}

impl SecretKey {
    /// Build a key from 32 bytes of cryptographically secure randomness.
    #[must_use]
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self(SigningKey::from_bytes(&seed))
    }

    /// Parse the output of [`SecretKey::to_secret_hex`].
    pub fn from_secret_hex(text: &str) -> Result<Self, SignatureError> {
        decode(text)
            .map(Self::from_seed)
            .ok_or(SignatureError::MalformedKey)
    }

    /// Export the secret itself. Only for writing key files.
    #[must_use]
    pub fn to_secret_hex(&self) -> String {
        hex::encode(self.0.to_bytes())
    }

    /// Public key in the form Guilds register: `ed25519:<hex>`.
    #[must_use]
    pub fn public_key(&self) -> String {
        format!("{SCHEME}{}", hex::encode(self.0.verifying_key().to_bytes()))
    }

    /// Sign a payload.
    #[must_use]
    pub fn sign(&self, payload: &SigningPayload) -> String {
        format!(
            "{SCHEME}{}",
            hex::encode(self.0.sign(&payload.0).to_bytes())
        )
    }
}

/// Check that `text` is a usable Ed25519 public key.
pub fn validate_public_key(text: &str) -> Result<(), SignatureError> {
    parse_public_key(text).map(|_| ())
}

/// Verify a signature made by [`SecretKey::sign`].
pub fn verify_signature(
    public_key: &str,
    payload: &SigningPayload,
    signature: &str,
) -> Result<(), SignatureError> {
    let key = parse_public_key(public_key)?;
    let signature = signature
        .strip_prefix(SCHEME)
        .and_then(decode)
        .map(|bytes| Signature::from_bytes(&bytes))
        .ok_or(SignatureError::MalformedSignature)?;
    key.verify_strict(&payload.0, &signature)
        .map_err(|_| SignatureError::Mismatch)
}

fn parse_public_key(text: &str) -> Result<VerifyingKey, SignatureError> {
    text.strip_prefix(SCHEME)
        .and_then(decode)
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
        .filter(|key| !key.is_weak())
        .ok_or(SignatureError::MalformedKey)
}

fn decode<const N: usize>(text: &str) -> Option<[u8; N]> {
    // One spelling per key, so that keys can be compared as strings.
    if text.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    hex::decode(text).ok()?.try_into().ok()
}
