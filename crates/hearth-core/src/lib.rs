//! # hearth-core
//!
//! Reference protocol implementation for **Hearth** (RFC-0001): a federated,
//! non-token compute commons for grassroots AI research.
//!
//! Core protocol invariants enforced by this crate:
//! 1. **Accountable Federation** — Every job and shard receipt is bound to a
//!    verifiable, non-anonymous Guild identity.
//! 2. **Open Artifacts Mandate** — Compute drawn from the commons is held in
//!    an [`OpennessEscrow`] until outputs are published under an open license.
//! 3. **Non-Transferable Mutual Credit** — Normalized Compute Units (NCU)
//!    cannot be traded and decay exponentially to prevent hoarding.
//! 4. **Zero Arbitrary Code** — Workloads declare pinned, audited runtime
//!    digests rather than executing untrusted user scripts.

pub mod accounts;
mod answers;
pub mod completions;
pub mod execution;
pub mod federation;
pub mod generation;
pub mod ledger;
pub mod likelihood;
pub mod manifest;
pub mod models;
pub mod names;
pub mod publication;
pub mod review;
pub mod sample;
pub mod signing;
pub mod standing;
pub mod verifier;

/// What a broker does with a runtime's answers (RFC-0008 §4.2).
/// Bump this when scores, output bytes or labels change. Otherwise two Guilds
/// can disagree about honest work even with the same runtime.
pub const RESULT_RULES: u32 = 1;

pub use accounts::{AccountEntry, AccountError, GuildAccount, LeaseOutcome, SignedAccount};
pub use answers::UnreadableAnswer;
pub use completions::{
    Completion, FinishReason, OutputError, PASS_RATE, ShardEncoder, ShardOutput,
};
pub use federation::{FederationError, FederationRouter, Guild, PeeringAgreement, ShardSettlement};
pub use generation::GenerationParams;
pub use ledger::{EscrowTerms, LedgerError, LedgerPolicy, MutualCreditLedger, PeerCredit};
pub use likelihood::{Likelihood, Score, fits_model, scores, scores_agree, scoring_temperature};
pub use manifest::{
    APPROVED_OPEN_LICENSES, ManifestError, SUPPORTED_API_VERSION, SUPPORTED_KIND, load_manifest,
    parse_manifest_toml, validate_manifest,
};
pub use models::{
    Account, ArtifactSpec, AuditMethod, EscrowStatus, Identity, JobManifest, MetadataSpec,
    OpennessEscrow, SchedulingSpec, ShardReceipt, ShardStatus, VerifierName, VerifierSpec,
    WorkloadPrimitive, WorkloadSpec,
};
pub use publication::{Finding, PublishTarget, ReportVerdict, judge_report};
pub use sample::{draw_sample, most_to_score, most_tokens};
pub use signing::{
    SecretKey, SignatureError, SigningPayload, validate_public_key, verify_signature,
};
pub use standing::{PeerRecord, Standing};
pub use verifier::{
    AuditWindow, MEMBERS_PER_AUDIT, Scorers, ShardVerifier, Submission, Verdict, outlasts_job,
};
