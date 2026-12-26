//! A peer that can sign even a false account.

#![allow(dead_code)]

use hearth_core::{AccountEntry, GuildAccount, LeaseOutcome, SecretKey, SignedAccount};

use crate::home::{AWAY, HOME, THIRD};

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
