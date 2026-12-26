//! A peer that can sign even a false account.

#![allow(dead_code)]

use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, SecretKey, SignedAccount};

use crate::home::{AWAY, HOME, THIRD};

/// A checked lease of a job of the other Guild. No worker relays it yet.
pub fn lease(id: u32, quoted_ncu: f64) -> hearth_client::api::Lease {
    use crate::home::{CUDA, manifest, t0};
    use hearth_client::api::{Lease, MAX_OUTPUT_BYTES};

    let job = hearth_core::parse_manifest_toml(&manifest("away", 1)).unwrap();
    Lease {
        lease_id: format!("{id:032x}"),
        job_id: "1".repeat(32),
        shard_index: 0,
        items_start: 0,
        items_end: 1,
        runtime: CUDA.into(),
        workload: job.workload,
        output_to_score: None,
        completions_to_score: vec![],
        max_output_bytes: MAX_OUTPUT_BYTES,
        quoted_ncu,
        expires_at: t0() + chrono::Duration::minutes(5),
    }
}

pub struct Book {
    pub peer: &'static str,
    pub key: SecretKey,
    pub end: GuildAccount,
    pub entries: Vec<AccountEntry>,
}

impl Book {
    pub fn new(peer: &'static str) -> Self {
        let seed = match peer {
            AWAY => 10,
            THIRD => 11,
            _ => panic!("no such peer"),
        };
        Self {
            peer,
            key: SecretKey::from_seed([seed; 32]),
            end: GuildAccount::default(),
            entries: vec![],
        }
    }

    pub fn add(&mut self, lease: &str, outcome: LeaseOutcome) {
        self.entries.push(self.end.add(lease, outcome).unwrap());
    }

    pub fn pay(&mut self, lease: &str, ncu: f64) {
        self.add(lease, LeaseOutcome::Paid { ncu });
    }

    pub fn page(&self, after: usize) -> SignedAccount {
        self.end
            .sign(self.peer, HOME, self.entries[after..].to_vec(), &self.key)
    }
}
