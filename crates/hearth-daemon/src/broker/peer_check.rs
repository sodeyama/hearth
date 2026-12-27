//! What the working Guild needs to review a verdict. Never open the broker
//! for writing or depend on what the peer is willing to serve today.

use std::fs::File;
use std::io::Read;

use hearth_client::api::{Lease, MAX_OUTPUT_BYTES};
use hearth_client::auth::{job_id, sha256_hex};
use hearth_core::names::is_lower_hex;
use hearth_core::review::{Refutation, Review};
use hearth_core::sample::score_batches;
use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, WorkloadPrimitive};
use rusqlite::{Connection, OpenFlags};

use super::{BrokerError, Result, check_text, invalid, read_manifest};
use crate::store::{self, publications, received, relay};
use crate::{GuildConfig, Runner, RunnerKind, WorkerConfig};

/// The current signed header commits to all earlier entries. Rebuild the
/// account one entry at a time, keeping only the one we want.
fn signed_entry(db: &Connection, peer: &str, guild: &str, id: &str) -> Result<AccountEntry> {
    let missing = || invalid("no saved decision for this delivery, run `hearthd peer sync` first");
    let (key, header) = received::latest(db, peer)?.ok_or_else(missing)?;
    if !header.entries.is_empty() {
        return Err(invalid("unexpected entries in the saved account header"));
    }
    let mut account = GuildAccount::default();
    let mut found = None;
    for number in 1..=header.number {
        let entry = received::entry(db, peer, number)?
            .ok_or(BrokerError::NotFound("saved account entry"))?;
        if entry.number != number {
            return Err(invalid("saved account entries are out of order"));
        }
        let checked = account.add(&entry.lease_id, entry.outcome)?;
        if checked.lease_id == id && found.replace(checked).is_some() {
            return Err(invalid("two decisions for this lease"));
        }
    }
    account.follow(&header, peer, guild, &key)?;
    found.ok_or_else(missing)
}

/// An operator can inspect the receipts before committing any model time.
#[derive(Debug)]
pub struct PeerCheck {
    peer: String,
    number: u64,
    proof: Refutation,
    lease: Lease,
    bytes: Vec<u8>,
    tokens: Vec<u32>,
    min_vram_gb: u32,
    approved: Vec<String>,
}

impl PeerCheck {
    /// Only a relay knows which peer a lease ID belongs to. A matching ID
    /// in another Guild's account has no bearing on this delivery.
    pub fn load(config: &GuildConfig, id: &str) -> Result<Self> {
        if !is_lower_hex(id, 32) {
            return Err(invalid("expected a lease ID of 32 lower-case hex digits"));
        }
        let db = Connection::open_with_flags(
            config.data_dir.join("guild.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let relay::Delivered {
            peer,
            member,
            lease,
            answers,
            output,
            receipt,
        } = relay::delivered(&db, id)?.ok_or(BrokerError::NotFound("relayed delivery"))?;
        let entry = signed_entry(&db, &peer, &config.domain, id)?;
        if !matches!(entry.outcome, LeaseOutcome::Refuted { .. }) {
            return Err(invalid("the peer did not refute this delivery"));
        }
        let signed = publications::signed(&db, &lease.job_id)?;
        let worker = store::member(&db, &member)?
            .ok_or(BrokerError::NotFound("member who delivered this result"))?;
        drop(db);

        let requester = &signed.requester;
        let manifest = read_manifest(&peer, requester, &signed.manifest, &signed.signature)?;
        if job_id(&peer, &requester.canonical_id(), &signed.manifest) != lease.job_id
            || lease.workload != manifest.workload
            || manifest.shard_items(lease.shard_index) != (lease.items_start..lease.items_end)
            || lease.items_start >= lease.items_end
            || (lease.workload.verifier.is_some()
                && answers.len() != (lease.items_end - lease.items_start) as usize)
        {
            return Err(invalid("saved lease does not match the signed job"));
        }
        if receipt.worker != worker.identity
            || receipt.worker.guild_domain != config.domain
            || lease.lease_id != id
            || receipt.lease_id != id
            || receipt.job_id != lease.job_id
            || receipt.shard_index != lease.shard_index
            || receipt.runtime != lease.runtime
            || receipt.output_sha256 != output
            || !is_lower_hex(&output, 64)
            || lease.output_to_score.is_none() != lease.completions_to_score.is_empty()
            || lease
                .output_to_score
                .as_ref()
                .is_some_and(|text| *text != output)
        {
            return Err(invalid("saved receipt does not match the lease"));
        }

        let mut bytes = Vec::new();
        let limit = lease.max_output_bytes.min(MAX_OUTPUT_BYTES);
        File::open(config.data_dir.join("outputs").join(&output))?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > limit || sha256_hex(&bytes) != output {
            return Err(invalid("the stored output differs from the signed receipt"));
        }
        let items = lease.items_start..lease.items_end;
        let checked = check_text(&lease.workload, items, &answers, &bytes)?;
        if lease.workload.verifier.is_some() && checked.metrics != receipt.metrics {
            return Err(invalid("the saved metrics differ from the labels"));
        }
        let tokens = checked.most_tokens;
        let number = entry.number;
        let proof = Refutation::check(
            &manifest,
            requester,
            receipt,
            &lease.completions_to_score,
            entry,
            &tokens,
        )
        .map_err(invalid)?;
        Ok(Self {
            peer,
            number,
            proof,
            lease,
            bytes,
            tokens,
            min_vram_gb: manifest.scheduling.min_vram_gb,
            approved: config.approved_runtimes.clone(),
        })
    }

    #[must_use]
    pub fn peer(&self) -> &str {
        &self.peer
    }

    #[must_use]
    pub fn number(&self) -> u64 {
        self.number
    }

    #[must_use]
    pub fn proof(&self) -> &Refutation {
        &self.proof
    }

    /// Check the operator's offer before selecting a model. Only current
    /// runtime approvals matter. No work is borrowed by this command.
    #[must_use]
    pub fn permits(&self, runtime: &str, vram_gb: u32, primitives: &[WorkloadPrimitive]) -> bool {
        self.min_vram_gb <= vram_gb
            && (primitives.is_empty() || primitives.contains(&self.lease.workload.primitive))
            && self.approved.iter().any(|name| name == runtime)
            && self
                .lease
                .workload
                .runtimes
                .iter()
                .any(|name| name == runtime)
    }

    /// Use only a runtime the machine offers and the Guild still approves.
    /// The operator needs the worker's settings, not its credentials.
    pub async fn run(&self, config: &WorkerConfig) -> Result<(String, Review)> {
        let runtime = config
            .runtimes
            .iter()
            .find(|runtime| {
                runtime.runner != RunnerKind::DryRun
                    && self.permits(&runtime.reference, config.vram_gb, &config.primitives)
            })
            .ok_or_else(|| invalid("the worker offers no approved scoring runtime for this job"))?;
        let local = WorkerConfig {
            runtimes: vec![runtime.clone()],
            ..config.clone()
        };
        let (name, runner) = local
            .runners()
            .map_err(|err| invalid(err.to_string()))?
            .pop()
            .expect("one configured runtime");
        let checked = self.score_with(&name, runner.as_ref()).await?;
        Ok((name, checked))
    }

    /// Like a worker with a custom runner. The caller provides the runtime
    /// reference and its implementation. Never rewrite the original lease.
    pub async fn score_with(&self, runtime: &str, runner: &dyn Runner) -> Result<Review> {
        if !self.permits(runtime, u32::MAX, &[]) {
            return Err(invalid("this runtime is not approved for the job"));
        }
        let mut lease = self.lease.clone();
        lease.runtime = runtime.to_owned();
        lease.output_to_score = Some(self.proof.delivery().output_sha256.clone());
        let mut all = Vec::with_capacity(self.tokens.len());
        for range in score_batches(&self.tokens) {
            lease.completions_to_score = range.map(|n| n as u32).collect();
            let found = runner
                .score(&lease, &self.bytes)
                .await
                .map_err(|err| invalid(err.to_string()))?;
            if found.scores.len() != lease.completions_to_score.len() {
                return Err(invalid("the runner returned the wrong number of scores"));
            }
            if lease.workload.verifier.is_some() && found.metrics != self.proof.delivery().metrics {
                return Err(invalid("the runner found different labels"));
            }
            all.extend(found.scores);
        }
        self.proof.review(&all).map_err(invalid)
    }
}
