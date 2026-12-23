//! Runners execute a leased shard with one particular runtime.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::future::Future;
use std::pin::Pin;

use hearth_client::api::Lease;
use hearth_core::SigningPayload;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Runtime reference reserved for [`DryRunner`]. The digest is the SHA-256 of
/// `hearth dry-run v1`; no image exists behind it.
pub const DRY_RUN_RUNTIME: &str =
    "hearth/dry-run@sha256:85049457a096e8c9a891331aa2f73e9bdd52737df59f8855b11e1a8300ef613f";

/// Result of executing a shard.
#[derive(Debug, Clone, PartialEq)]
pub struct ShardOutput {
    pub bytes: Vec<u8>,
    pub metrics: BTreeMap<String, f64>,
}

/// The runtime could not produce a result.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct RunnerError(pub String);

/// Future returned by [`Runner::run`].
pub type Running<'a> = Pin<Box<dyn Future<Output = Result<ShardOutput, RunnerError>> + Send + 'a>>;

/// Executes shards.
///
/// The future shares its thread with lease renewal, so it must not block: put
/// heavy work in a child process or `spawn_blocking`. Dropping it must stop the
/// work, because that is how a lost lease or a shutdown is signalled.
pub trait Runner: Send + Sync {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a>;
}

/// Produces deterministic placeholder output without running a model, to try
/// out a Guild end to end.
///
/// It only serves [`DRY_RUN_RUNTIME`], so it can never pass off placeholders as
/// the output of a real runtime.
#[derive(Debug, Clone, Copy)]
pub struct DryRunner;

impl Runner for DryRunner {
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a> {
        Box::pin(async move {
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
}
