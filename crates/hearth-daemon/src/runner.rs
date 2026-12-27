//! Runners execute a leased shard with one particular runtime.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::future::Future;
use std::pin::Pin;

use hearth_client::api::Lease;
use hearth_core::sample::score_batches;
use hearth_core::{Score, ShardOutput, SigningPayload};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Runtime reference reserved for [`DryRunner`]. The digest is the SHA-256 of
/// `hearth dry-run v1`; no image exists behind it.
pub const DRY_RUN_RUNTIME: &str =
    "hearth/dry-run@sha256:85049457a096e8c9a891331aa2f73e9bdd52737df59f8855b11e1a8300ef613f";

/// The runtime could not produce a result.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct RunnerError(pub String);

/// What a worker finds out about an output that it did not write (RFC-0006).
#[derive(Debug, Clone, PartialEq)]
pub struct ShardScores {
    /// Computed again from the output.
    pub metrics: BTreeMap<String, f64>,
    /// One per completion that the lease names; see [`hearth_core::scores`].
    pub scores: Vec<Score>,
}

/// Future returned by the methods of a [`Runner`].
pub type Running<'a, T> = Pin<Box<dyn Future<Output = Result<T, RunnerError>> + Send + 'a>>;

/// Executes shards.
///
/// The futures share their thread with lease renewal, so they must not block: put
/// heavy work in a child process or `spawn_blocking`. Dropping one must stop the
/// work, because that is how a lost lease or a shutdown is signalled.
pub trait Runner: Send + Sync {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput>;

    /// Score those completions that the lease names, in the output that another worker
    /// submitted for this shard.
    fn score<'a>(&'a self, lease: &'a Lease, output: &'a [u8]) -> Running<'a, ShardScores>;

    /// Repeat an audit for the operator, including every completion in the shard.
    /// `tokens` gives the upper bounds from [`hearth_core::sample::most_tokens`].
    /// Runners may reuse the checked inputs across batches.
    fn score_all<'a>(
        &'a self,
        mut lease: Lease,
        output: &'a [u8],
        tokens: &'a [u32],
    ) -> Running<'a, ShardScores> {
        Box::pin(async move {
            let mut result: Option<ShardScores> = None;
            for range in score_batches(tokens) {
                lease.completions_to_score = range.map(|n| n as u32).collect();
                let part = self.score(&lease, output).await?;
                if part.scores.len() != lease.completions_to_score.len() {
                    return Err(RunnerError(
                        "the runner returned the wrong number of scores".into(),
                    ));
                }
                if let Some(all) = &mut result {
                    if all.metrics != part.metrics {
                        return Err(RunnerError("the labels changed between batches".into()));
                    }
                    all.scores.extend(part.scores);
                } else {
                    result = Some(part);
                }
            }
            result.ok_or_else(|| RunnerError("no completions to score".into()))
        })
    }
}

/// Produces deterministic placeholder output without running a model, to try
/// out a Guild end to end.
///
/// It only serves [`DRY_RUN_RUNTIME`], so it can never pass off placeholders as
/// the output of a real runtime.
#[derive(Debug, Clone, Copy)]
pub struct DryRunner;

impl Runner for DryRunner {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(async move {
            if lease.workload.verifier.is_some() {
                let message = "a dry run has no answers for the job's verifier";
                return Err(RunnerError(message.to_string()));
            }
            let mut lines = String::new();
            for item in lease.items_start..lease.items_end {
                let payload = SigningPayload::new("hearth/dry-run/v1")
                    .field(&lease.workload.dataset_sha256)
                    .field(item.to_be_bytes());
                let digest = hex::encode(Sha256::digest(payload.as_bytes()));
                writeln!(lines, r#"{{"item":{item},"digest":"{digest}"}}"#)
                    .expect("writing to a string cannot fail");
            }
            Ok(ShardOutput {
                bytes: lines.into_bytes(),
                metrics: BTreeMap::new(),
            })
        })
    }

    fn score<'a>(&'a self, _: &'a Lease, _: &'a [u8]) -> Running<'a, ShardScores> {
        let message = "a dry run has no model to score text with";
        Box::pin(async move { Err(RunnerError(message.to_string())) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::parse_manifest_toml;

    #[tokio::test]
    async fn a_dry_run_does_not_pretend_to_answer() {
        let scored = include_str!("../../../examples/gsm-hard-rlvr.hearth.toml");
        let mut lease = Lease {
            lease_id: "lease".to_string(),
            job_id: "job".to_string(),
            shard_index: 0,
            items_start: 0,
            items_end: 2,
            runtime: DRY_RUN_RUNTIME.to_string(),
            workload: parse_manifest_toml(scored).unwrap().workload,
            output_to_score: None,
            completions_to_score: vec![],
            max_output_bytes: hearth_client::api::MAX_OUTPUT_BYTES,
            quoted_ncu: 0.5,
            expires_at: chrono::Utc::now(),
        };
        let err = DryRunner.run(&lease).await.unwrap_err();
        assert!(err.to_string().contains("no answers"), "{err}");
        lease.workload.verifier = None;
        assert!(DryRunner.run(&lease).await.is_ok());
    }
}
