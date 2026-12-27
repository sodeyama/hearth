//! A working Guild can check a verdict without asking the other broker again
//! (RFC-0008 §5.3). Account acceptance never depends on these checks.

use crate::likelihood::{evidence, fits_model, scores_agree, strongest_evidence};
use crate::names::{is_handle, is_lower_hex};
use crate::sample::possible_sample;
use crate::{
    AccountEntry, AuditMethod, Identity, JobManifest, LeaseOutcome, Score, ShardReceipt,
    ShardVerifier,
};

/// The two kinds of delivery need different checks. A writer supplied no scores.
/// A scorer saw the sample before signing a receipt for it.
#[derive(Debug)]
pub struct Refutation {
    delivery: ShardReceipt,
    deciding: Vec<ShardReceipt>,
    places: Vec<u32>,
    count: usize,
}

fn finite(scores: &[Score]) -> bool {
    scores
        .iter()
        .all(|s| s.temperature.is_finite() && s.foreign.is_finite())
}

impl Refutation {
    /// Match a saved receipt against an entry from a verified account. The caller
    /// checks the signed manifest, the original lease and the bytes on disk.
    /// `assigned` gives the places on a scoring lease, or none for a writer.
    pub fn check(
        manifest: &JobManifest,
        requester: &Identity,
        delivery: ShardReceipt,
        assigned: &[u32],
        entry: AccountEntry,
        tokens: &[u32],
    ) -> Result<Self, &'static str> {
        let LeaseOutcome::Refuted {
            scores,
            completions,
        } = entry.outcome
        else {
            return Err("this entry does not refute the delivery");
        };
        if !manifest.scheduling.peers
            || manifest.scheduling.audit != AuditMethod::Likelihood
            || requester.guild_domain != manifest.metadata.guild
            || requester.handle != manifest.metadata.author
        {
            return Err("expected a shared job signed by its requester");
        }
        let verifier = ShardVerifier::for_manifest(manifest);
        if delivery.lease_id != entry.lease_id
            || delivery.worker.guild_domain == requester.guild_domain
            || delivery.worker.is_like(requester)
            || !verifier.is_admissible(&delivery)
            || delivery.verify_signature().is_err()
            || delivery.scores.len() != assigned.len()
            || !finite(&delivery.scores)
        {
            return Err("the delivery does not match the job and lease");
        }
        if !(2..=3).contains(&scores.len()) {
            return Err("a refutation needs two or three deciding receipts");
        }
        if tokens.len() != manifest.completions(delivery.shard_index) as usize
            || !possible_sample(tokens, &completions)
        {
            return Err("the named places are not a possible sample of this shard");
        }
        if !assigned.is_empty() && assigned != completions {
            return Err("the peer changed the sample after we scored it");
        }
        for (i, receipt) in scores.iter().enumerate() {
            let worker = &receipt.worker;
            if !is_lower_hex(&receipt.lease_id, 32)
                || receipt.lease_id == delivery.lease_id
                || receipt.job_id != delivery.job_id
                || receipt.shard_index != delivery.shard_index
                || receipt.output_sha256 != delivery.output_sha256
                || !verifier.is_admissible_audit(receipt)
                || receipt.scores.len() != completions.len()
                || !finite(&receipt.scores)
                || (manifest.workload.verifier.is_some() && receipt.metrics != delivery.metrics)
            {
                return Err("a deciding receipt does not match this job, shard, text and sample");
            }
            if !is_handle(&worker.handle)
                || worker.guild_domain != requester.guild_domain
                || worker.is_like(requester)
                || worker.is_like(&delivery.worker)
                || scores[..i].iter().any(|other| {
                    worker.is_like(&other.worker) || receipt.lease_id == other.lease_id
                })
            {
                return Err("the deciding receipts must come from distinct eligible members");
            }
            receipt
                .verify_signature()
                .map_err(|_| "invalid signature on a deciding receipt")?;
        }
        Ok(Self {
            delivery,
            deciding: scores,
            places: completions,
            count: tokens.len(),
        })
    }

    #[must_use]
    pub fn delivery(&self) -> &ShardReceipt {
        &self.delivery
    }

    #[must_use]
    pub fn deciding(&self) -> &[ShardReceipt] {
        &self.deciding
    }

    #[must_use]
    pub fn places(&self) -> &[u32] {
        &self.places
    }

    /// How many completions the operator has to score, including the rest.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }
}

/// A local score at a place the peer named. Rank 1 is the highest score.
/// Ties share a rank. The two numbers can tell different stories.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub place: u32,
    pub local: Score,
    pub temperature_rank: usize,
    pub foreign_rank: usize,
    /// In receipt order. An entire set agrees only if every place agrees.
    pub matches: Vec<bool>,
    /// Whether our member gave this score, if they scored the text.
    pub matches_delivery: Option<bool>,
}

/// A finding for the operator. It never changes the account or a member's standing.
#[derive(Clone, Debug)]
pub struct Review {
    pub comparisons: Vec<Comparison>,
    /// Do the deciding scores support the claim, even before recomputing them?
    pub supported: bool,
    /// Do our own scores refute what our member handed in?
    pub repeated: bool,
    pub sample_evidence: f64,
    pub whole_evidence: f64,
    pub strongest_evidence: f64,
}

impl Review {
    /// Whether both the evidence and its verdict stand up to the check.
    #[must_use]
    pub fn confirmed(&self) -> bool {
        self.supported
            && self.repeated
            && self
                .comparisons
                .iter()
                .all(|c| c.matches.iter().all(|&m| m))
    }
}

impl Refutation {
    /// Compare each receipt with a fresh scoring of the whole shard in output order.
    pub fn review(&self, local: &[Score]) -> Result<Review, &'static str> {
        if local.len() != self.count || !finite(local) {
            return Err("expected a finite local score for every completion");
        }
        let named: Vec<_> = self.places.iter().map(|&i| local[i as usize]).collect();
        let submitted = &self.delivery.scores;
        let refutes = |scores: &[Score]| {
            if submitted.is_empty() {
                !fits_model(scores)
            } else {
                !scores_agree(submitted, scores)
            }
        };
        let judges = &self.deciding;
        let agree = |i: usize, j: usize| scores_agree(&judges[i].scores, &judges[j].scores);
        // Agreement within a tolerance need not be transitive. Both of the first
        // two scores can agree with the third without agreeing with one another.
        let supported = if judges.len() == 2 {
            agree(0, 1)
        } else {
            !agree(0, 1) && agree(0, 2) && agree(1, 2)
        } && judges.iter().all(|r| refutes(&r.scores));
        let comparisons = self
            .places
            .iter()
            .zip(&named)
            .enumerate()
            .map(|(i, (&place, &score))| {
                let matches = |s: &Score| scores_agree(&[score], &[*s]);
                Comparison {
                    place,
                    local: score,
                    temperature_rank: 1 + local
                        .iter()
                        .filter(|s| s.temperature > score.temperature)
                        .count(),
                    foreign_rank: 1 + local.iter().filter(|s| s.foreign > score.foreign).count(),
                    matches: judges.iter().map(|r| matches(&r.scores[i])).collect(),
                    matches_delivery: submitted.get(i).map(matches),
                }
            })
            .collect();
        Ok(Review {
            comparisons,
            supported,
            repeated: refutes(&named),
            sample_evidence: evidence(&named),
            whole_evidence: evidence(local),
            strongest_evidence: strongest_evidence(local, named.len()),
        })
    }
}
