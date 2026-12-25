//! Request and manifest signing (RFC-0002 §7).

use hearth_core::SigningPayload;
use sha2::{Digest, Sha256};

/// Canonical member ID of the caller, such as `github:alice@guild.example`.
pub const MEMBER_HEADER: &str = "x-hearth-member";
/// Milliseconds since the Unix epoch when the request was signed.
pub const TIMESTAMP_HEADER: &str = "x-hearth-timestamp";
/// Signature over [`request_payload`], or over [`answer_payload`] in an answer to a peer.
pub const SIGNATURE_HEADER: &str = "x-hearth-signature";

/// Largest accepted difference between the clocks of client and broker.
pub const MAX_CLOCK_SKEW_MS: i64 = 60_000;

/// What a client signs to authenticate one HTTP request.
///
/// `target` is the path and query exactly as sent. Naming the Guild keeps a
/// request to one broker from being replayed against another.
#[must_use]
pub fn request_payload(
    guild: &str,
    member_id: &str,
    method: &str,
    target: &str,
    timestamp_ms: i64,
    body: &[u8],
) -> SigningPayload {
    SigningPayload::new("hearth/request/v1")
        .field(guild)
        .field(member_id)
        .field(method)
        .field(target)
        .field(timestamp_ms.to_be_bytes())
        .field(Sha256::digest(body))
}

/// What a broker signs to answer a peer (RFC-0008 §4.4).
///
/// The signature of the request stands for everything in it, so an answer fits one
/// question and cannot be used again.
#[must_use]
pub fn answer_payload(request_signature: &str, status: u16, body: &[u8]) -> SigningPayload {
    answer_payload_of(request_signature, status, Sha256::digest(body).into())
}

/// The same for a body with this SHA-256, so that nobody has to hold a large one in memory.
#[must_use]
pub fn answer_payload_of(
    request_signature: &str,
    status: u16,
    body_sha256: [u8; 32],
) -> SigningPayload {
    SigningPayload::new("hearth/answer/v1")
        .field(request_signature)
        .field(status.to_be_bytes())
        .field(body_sha256)
}

/// What a requester signs to submit a manifest.
#[must_use]
pub fn manifest_payload(guild: &str, manifest: &str) -> SigningPayload {
    SigningPayload::new("hearth/manifest/v1")
        .field(guild)
        .field(manifest)
}

/// Content-derived ID of a job. It makes submission idempotent, and a Guild cannot
/// show two manifests under one ID.
#[must_use]
pub fn job_id(guild: &str, requester_id: &str, manifest: &str) -> String {
    let payload = SigningPayload::new("hearth/job-id/v1")
        .field(guild)
        .field(requester_id)
        .field(manifest);
    hex::encode(&Sha256::digest(payload.as_bytes())[..16])
}

/// Lowercase hex SHA-256, the digest format used throughout the protocol.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
