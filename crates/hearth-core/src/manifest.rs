//! Declarative TOML manifest loader and strict protocol invariant validator.
//!
//! Hearth enforces its core safety and openness guardrails before any shard is
//! scheduled: verifiable non-anonymous identities, OSI/open-data licenses,
//! public artifact repositories, and digest-pinned container/WASM runtimes.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use thiserror::Error;

use crate::generation::GenerationParams;
use crate::models::{
    ArtifactSpec, AuditMethod, JobManifest, MetadataSpec, WorkloadPrimitive, WorkloadSpec,
};
use crate::names::{HANDLE_FORMS, is_commit, is_guild_domain, is_handle, is_lower_hex};
use crate::publication::PublishTarget;

/// Protocol schema version supported by this build.
pub const SUPPORTED_API_VERSION: &str = "hearth/v1alpha1";

/// Supported manifest kind.
pub const SUPPORTED_KIND: &str = "AsyncJob";

/// Upper bound on equivalent runtimes per job.
const MAX_RUNTIMES: usize = 8;

/// Longest name of a job, and longest publish target, in bytes. Whoever lists jobs gets
/// both for each of them.
const MAX_NAME_BYTES: usize = 200;
const MAX_TARGET_BYTES: usize = 256;

/// Approved OSI and open-data licenses under the Open Artifacts Mandate.
pub const APPROVED_OPEN_LICENSES: &[&str] = &[
    "Apache-2.0",
    "MIT",
    "BSD-3-Clause",
    "CC-BY-4.0",
    "CC0-1.0",
    "ODC-By",
];

/// Errors produced while loading, parsing, or validating a [`JobManifest`].
#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("failed to read manifest file: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to parse TOML manifest: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("manifest violated {} protocol invariant(s):\n{}", .0.len(), format_errors(.0))]
    Validation(Vec<String>),
}

fn format_errors(errors: &[String]) -> String {
    errors
        .iter()
        .map(|err| format!("  - {err}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Load, parse, and validate a `.hearth.toml` manifest from disk.
pub fn load_manifest(path: impl AsRef<Path>) -> Result<JobManifest, ManifestError> {
    let raw = fs::read_to_string(path)?;
    parse_manifest_toml(&raw)
}

/// Parse a TOML manifest string and enforce all Hearth protocol invariants.
pub fn parse_manifest_toml(content: &str) -> Result<JobManifest, ManifestError> {
    let manifest: JobManifest = toml::from_str(content)?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Validate all Hearth protocol invariants on an already-parsed [`JobManifest`].
pub fn validate_manifest(manifest: &JobManifest) -> Result<(), ManifestError> {
    let mut errors = Vec::new();

    if manifest.api_version != SUPPORTED_API_VERSION {
        errors.push(format!(
            "unsupported api_version '{}' (expected '{SUPPORTED_API_VERSION}')",
            manifest.api_version
        ));
    }

    experiment_errors(
        &manifest.kind,
        &manifest.metadata,
        &manifest.artifact,
        &manifest.workload,
        &mut errors,
    );

    if manifest.scheduling.shard_size == 0 {
        errors.push("scheduling.shard_size must be a positive integer".to_string());
    }

    let price = manifest.scheduling.ncu_per_shard;
    if !price.is_finite() || price <= 0.0 {
        errors.push("scheduling.ncu_per_shard must be finite and positive".to_string());
    }

    if manifest.scheduling.audit == AuditMethod::Likelihood
        && manifest.workload.primitive == WorkloadPrimitive::TrainLocalStep
    {
        errors.push(
            "scheduling.audit = \"likelihood\" needs a workload that generates text".to_string(),
        );
    }

    // Only equal hardware repeats the same bytes, so the other Guild could not
    // check a verdict.
    if manifest.scheduling.peers && manifest.scheduling.audit != AuditMethod::Likelihood {
        errors.push("scheduling.peers needs scheduling.audit = \"likelihood\"".to_string());
    }

    if !(0.01..=1.0).contains(&manifest.scheduling.spot_check_rate) {
        errors.push("scheduling.spot_check_rate must be within [0.01, 1.0]".to_string());
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(ManifestError::Validation(errors))
    }
}

pub fn validate_experiment(
    kind: &str,
    metadata: &MetadataSpec,
    artifact: &ArtifactSpec,
    workload: &WorkloadSpec,
) -> Result<(), ManifestError> {
    let mut errors = Vec::new();
    experiment_errors(kind, metadata, artifact, workload, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ManifestError::Validation(errors))
    }
}

fn experiment_errors(
    kind: &str,
    metadata: &MetadataSpec,
    artifact: &ArtifactSpec,
    workload: &WorkloadSpec,
    errors: &mut Vec<String>,
) {
    if kind != SUPPORTED_KIND {
        errors.push(format!(
            "unsupported kind '{kind}' (expected '{SUPPORTED_KIND}')"
        ));
    }

    let name = &metadata.name;
    if name.trim().is_empty() {
        errors.push("metadata.name must be non-empty".to_string());
    }
    if name.len() > MAX_NAME_BYTES || name.contains(char::is_control) {
        errors.push(format!(
            "metadata.name must be a single line of at most {MAX_NAME_BYTES} bytes"
        ));
    }

    // Invariant: Accountable, non-anonymous identity.
    if !is_handle(&metadata.author) {
        errors.push(format!(
            "metadata.author {:?} must be {HANDLE_FORMS}; anonymous jobs are prohibited",
            metadata.author,
        ));
    }

    if !is_guild_domain(&metadata.guild) {
        errors.push(format!(
            "metadata.guild '{}' must be a valid federated guild domain",
            metadata.guild
        ));
    }

    // Invariant: Open Artifacts Mandate.
    if !APPROVED_OPEN_LICENSES.contains(&metadata.license.as_str()) {
        errors.push(format!(
            "metadata.license '{}' is not an approved open license ({})",
            metadata.license,
            APPROVED_OPEN_LICENSES.join(", ")
        ));
    }

    if artifact.publish_target.len() > MAX_TARGET_BYTES {
        errors.push(format!(
            "artifact.publish_target must have at most {MAX_TARGET_BYTES} bytes"
        ));
    }

    // A target that cannot be checked would cost the requester the collateral.
    if PublishTarget::parse(&artifact.publish_target).is_none() {
        errors.push(format!(
            "artifact.publish_target '{}' must name one public repository \
             (hf://datasets/<owner>/<name>, hf://<owner>/<name>, github://<owner>/<name>, \
             zenodo://<record>)",
            artifact.publish_target
        ));
    }

    if !(1..=168).contains(&artifact.publication_deadline_hours) {
        errors.push(
            "artifact.publication_deadline_hours must be between 1 and 168 hours".to_string(),
        );
    }

    // Invariant: Zero arbitrary code execution (digest-pinned runtime required).
    let runtimes = &workload.runtimes;
    if !(1..=MAX_RUNTIMES).contains(&runtimes.len()) {
        errors.push(format!(
            "workload.runtimes must list between 1 and {MAX_RUNTIMES} runtimes"
        ));
    }
    for runtime in runtimes {
        if !has_pinned_sha256_digest(runtime) {
            errors.push(format!(
                "workload.runtimes entry '{runtime}' must be pinned to an immutable '@sha256:<64-hex>' digest"
            ));
        }
    }
    if runtimes.iter().collect::<BTreeSet<_>>().len() != runtimes.len() {
        errors.push("workload.runtimes must not contain duplicates".to_string());
    }

    if workload.model_uri.trim().is_empty() || workload.model_revision.trim().is_empty() {
        errors.push(
            "workload.model_uri and workload.model_revision must be pinned and non-empty"
                .to_string(),
        );
    }

    // A branch or tag can move after the job was accepted.
    if workload.model_uri.starts_with("hf://") && !is_commit(&workload.model_revision) {
        errors.push(format!(
            "workload.model_revision '{}' must be a full 40-character commit hash",
            workload.model_revision
        ));
    }

    if workload.dataset_uri.trim().is_empty() {
        errors.push("workload.dataset_uri must reference a public dataset".to_string());
    }

    if !is_lower_hex(&workload.dataset_sha256, 64) {
        errors.push(
            "workload.dataset_sha256 must be a valid 64-character lowercase SHA-256 hex digest"
                .to_string(),
        );
    }

    if workload.dataset_items == 0 {
        errors.push("workload.dataset_items must be a positive integer".to_string());
    }

    if workload.primitive != WorkloadPrimitive::TrainLocalStep
        && let Err(err) = GenerationParams::from_workload(workload)
    {
        errors.push(format!("workload.params: {err}"));
    }

    match (&workload.verifier, workload.primitive) {
        (None, WorkloadPrimitive::RlRollout) => errors.push(
            "rl.rollout workloads must declare a deterministic workload.verifier".to_string(),
        ),
        (Some(_), WorkloadPrimitive::TrainLocalStep) => {
            errors.push("workload.verifier needs a workload that generates text".to_string());
        }
        (Some(verifier), _) if verifier.answer_field.is_empty() => {
            errors.push("workload.verifier.answer_field must be non-empty".to_string());
        }
        _ => {}
    }
}

fn has_pinned_sha256_digest(runtime: &str) -> bool {
    let Some((prefix, digest)) = runtime.rsplit_once("@sha256:") else {
        return false;
    };
    !prefix.trim().is_empty() && is_lower_hex(digest, 64)
}
