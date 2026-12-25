//! A Guild with two peers, and injected time and dice.

#![allow(dead_code)] // Each test file uses a part of it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use chrono::{DateTime, TimeZone, Utc};
use hearth_client::api::{Lease, LeaseRequest, PeerLeaseRequest, PeerWorker, SubmitJob};
use hearth_client::auth::{manifest_payload, sha256_hex};
use hearth_core::{Identity, Score, SecretKey, ShardReceipt};
use hearth_daemon::{Broker, BrokerError, GuildConfig, SignedRequest, create_missing_broker_key};
use rusqlite::types::FromSql;
use rusqlite::{Connection, params};
use tempfile::TempDir;

pub const HOME: &str = "guild.home.example";
pub const AWAY: &str = "guild.away.example";
pub const THIRD: &str = "guild.third.example";
pub const CUDA: &str =
    "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";
pub const MLX: &str = "mlx@sha256:2222222222222222222222222222222222222222222222222222222222222222";

pub fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 25, 0, 0, 0).unwrap()
}

/// Somebody with a key, vouched for by a Guild.
#[derive(Clone)]
pub struct Node {
    pub identity: Identity,
    pub key: SecretKey,
}

pub fn node(name: &str, guild: &str, seed: u8) -> Node {
    let key = SecretKey::from_seed([seed; 32]);
    Node {
        identity: Identity::new(format!("github:{name}"), guild, key.public_key()),
        key,
    }
}

pub fn bob() -> Node {
    node("bob", AWAY, 20)
}

pub fn eve() -> Node {
    node("eve", AWAY, 21)
}

pub fn zoe() -> Node {
    node("zoe", THIRD, 22)
}

impl Node {
    pub fn id(&self) -> String {
        self.identity.canonical_id()
    }

    /// Whom their leases count for.
    pub fn holder(&self) -> String {
        if self.identity.guild_domain == HOME {
            self.id()
        } else {
            self.identity.guild_domain.clone()
        }
    }
}

/// A Guild with two peers. Alice wants work done, and there are four other members.
pub struct Home {
    pub dir: TempDir,
    pub config: GuildConfig,
    pub broker: Broker,
    pub alice: Node,
    pub members: [Node; 4],
    /// Whether the dice want every result to be audited, or none.
    pub audits: Arc<AtomicBool>,
}

pub fn open(config: &GuildConfig) -> Broker {
    open_with(config, Arc::new(AtomicBool::new(true)))
}

fn open_with(config: &GuildConfig, audits: Arc<AtomicBool>) -> Broker {
    let dice = move || {
        Ok(if audits.load(Ordering::Relaxed) {
            0.0
        } else {
            0.99
        })
    };
    Broker::with_dice(config.clone(), dice).unwrap()
}

/// Nobody has asked for work yet.
pub fn sleeping_guild(change: impl Fn(&mut GuildConfig)) -> Home {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guild.toml");
    let [away, third] = [10, 11].map(|seed| SecretKey::from_seed([seed; 32]).public_key());
    let text = format!(
        r#"
domain = "{HOME}"
data_dir = "data"
approved_runtimes = ["{CUDA}", "{MLX}"]
[[peers]]
domain = "{AWAY}"
public_key = "{away}"
[[peers]]
domain = "{THIRD}"
public_key = "{third}"
"#
    );
    std::fs::write(&path, text).unwrap();
    let mut config = GuildConfig::load(&path).unwrap();
    change(&mut config);
    create_missing_broker_key(&config.data_dir).unwrap();
    let audits = Arc::new(AtomicBool::new(true));
    let broker = open_with(&config, audits.clone());
    let alice = node("alice", HOME, 1);
    let members = [("m1", 2), ("m2", 3), ("m3", 4), ("m4", 5)].map(|(n, s)| node(n, HOME, s));
    for member in members.iter().chain([&alice]) {
        broker.add_member(member.identity.clone(), t0()).unwrap();
    }
    Home {
        dir,
        config,
        broker,
        alice,
        members,
        audits,
    }
}

/// The same, but the first `awake` members have asked for work.
pub fn guild_with(awake: usize, change: impl Fn(&mut GuildConfig)) -> Home {
    let home = sleeping_guild(change);
    for member in &home.members[..awake] {
        assert!(home.lease(member, t0()).is_none());
    }
    home
}

pub fn guild(awake: usize) -> Home {
    guild_with(awake, |_| ())
}

pub fn offer() -> LeaseRequest {
    LeaseRequest {
        runtimes: vec![CUDA.to_string(), MLX.to_string()],
        vram_gb: 24,
        primitives: vec![],
    }
}

pub fn ask_for(worker: &Node, jobs: Vec<String>) -> PeerLeaseRequest {
    PeerLeaseRequest {
        offer: offer(),
        worker: PeerWorker {
            handle: worker.identity.handle.clone(),
            public_key: worker.identity.public_key.clone(),
        },
        jobs,
        max_quoted_ncu: f64::MAX,
        rules: hearth_core::RESULT_RULES,
    }
}

/// A request that nobody has sent before.
pub fn signed(now: DateTime<Utc>) -> SignedRequest {
    static REQUESTS: AtomicU32 = AtomicU32::new(0);
    let number = REQUESTS.fetch_add(1, Ordering::Relaxed);
    SignedRequest {
        sha256: sha256_hex(&number.to_be_bytes()),
        signed_at: now,
    }
}

/// A job with one item per shard, four texts per item, and 1 NCU per shard. An audit of
/// a shard costs 2 NCU.
pub fn manifest(name: &str, items: u32) -> String {
    format!(
        r#"
api_version = "hearth/v1alpha1"
kind = "AsyncJob"
[metadata]
name = "{name}"
author = "github:alice"
guild = "{HOME}"
license = "MIT"
[artifact]
publish_target = "hf://alice/results"
publication_deadline_hours = 24
[workload]
primitive = "data.synth"
runtimes = ["{CUDA}"]
model_uri = "hf://org/model"
model_revision = "a09a35458c702b33eeacc393d103063234e8bc28"
dataset_uri = "hf://org/data"
dataset_sha256 = "{digest}"
dataset_items = {items}
[workload.params]
rollouts_per_prompt = 4
[scheduling]
shard_size = 1
min_vram_gb = 16
ncu_per_shard = 1.0
spot_check_rate = 0.5
audit = "likelihood"
peers = true
"#,
        digest = "3".repeat(64),
    )
}

pub fn text(item: u32, style: &str) -> String {
    (0..4)
        .map(|rollout| {
            format!(
                r#"{{"item":{item},"rollout":{rollout},"text":"{style}{rollout}","finish_reason":"stop"}}"#
            ) + "\n"
        })
        .collect()
}

/// Scores of four texts that the model wrote, and somebody's who has not looked at them.
pub const FITTING: [f64; 4] = [-4.0, 1.0, -2.0, -6.0];
pub const MADE_UP: [f64; 4] = [-1.0, -1.0, -1.0, -1.0];
/// Scores of a text that the model cannot have written.
pub const ODD: [f64; 4] = [24.0, 1.0, -2.0, -6.0];

/// What a worker signs for a lease. Those who write have no scores.
pub fn receipt(node: &Node, lease: &Lease, output: &str, scores: &[f64]) -> ShardReceipt {
    let score = |&temperature| Score::from([temperature, 0.0]);
    ShardReceipt {
        lease_id: lease.lease_id.clone(),
        job_id: lease.job_id.clone(),
        shard_index: lease.shard_index,
        worker: node.identity.clone(),
        runtime: lease.runtime.clone(),
        output_sha256: sha256_hex(output.as_bytes()),
        metrics: [].into(),
        scores: scores.iter().map(score).collect(),
        signature: String::new(),
    }
    .signed(&node.key)
}

impl Home {
    pub fn submit(&self, manifest: &str) -> String {
        self.submit_for(&self.alice, manifest)
    }

    pub fn submit_for(&self, requester: &Node, manifest: &str) -> String {
        let manifest = manifest.replace("github:alice", &requester.identity.handle);
        let request = SubmitJob {
            signature: requester.key.sign(&manifest_payload(HOME, &manifest)),
            manifest,
        };
        let job = self
            .broker
            .submit_job(&requester.identity, &request, &[], t0());
        job.unwrap().job_id
    }

    pub fn lease_with(
        &self,
        node: &Node,
        offer: &LeaseRequest,
        now: DateTime<Utc>,
    ) -> Option<Lease> {
        self.broker
            .request_lease(&node.id(), &signed(now), offer, now)
            .unwrap()
    }

    pub fn lease(&self, node: &Node, now: DateTime<Utc>) -> Option<Lease> {
        self.lease_with(node, &offer(), now)
    }

    pub fn try_lend(
        &self,
        worker: &Node,
        now: DateTime<Utc>,
    ) -> Result<Option<Lease>, BrokerError> {
        let db = self.db();
        let mut query = db.prepare("SELECT id FROM jobs").unwrap();
        let ids = query.query_map([], |row| row.get(0)).unwrap();
        let ask = ask_for(worker, ids.collect::<rusqlite::Result<_>>().unwrap());
        self.broker
            .request_lease_for_peer(&worker.identity.guild_domain, &signed(now), &ask, now)
    }

    /// What a worker of a peer gets.
    pub fn lend(&self, worker: &Node, now: DateTime<Utc>) -> Option<Lease> {
        self.try_lend(worker, now).unwrap()
    }

    pub fn cancel(&self, job: &str, now: DateTime<Utc>) {
        let request = signed(now);
        let cancelled = self.broker.cancel_job(&self.alice.id(), job, &request, now);
        cancelled.unwrap();
    }

    pub fn give_up(&self, holder: &str, lease: &Lease, now: DateTime<Utc>) {
        self.broker
            .release_lease(holder, &lease.lease_id, &signed(now), now)
            .unwrap();
    }

    pub fn hand_in(&self, node: &Node, lease: &Lease, output: &str, scores: &[f64]) {
        self.hand_in_at(node, lease, output, scores, t0());
    }

    pub fn hand_in_at(
        &self,
        node: &Node,
        lease: &Lease,
        output: &str,
        scores: &[f64],
        now: DateTime<Utc>,
    ) {
        let receipt = receipt(node, lease, output, scores);
        self.broker
            .submit_receipt(&node.holder(), &lease.lease_id, &receipt, now)
            .unwrap();
    }

    /// Ask for work, in the way of a member or of a worker of a peer.
    pub fn ask(&self, node: &Node, now: DateTime<Utc>) -> Option<Lease> {
        if node.identity.guild_domain == HOME {
            self.lease(node, now)
        } else {
            self.lend(node, now)
        }
    }

    /// Let somebody write the text of the next shard. Returns the text.
    pub fn write(&self, node: &Node) -> String {
        self.write_at(node, t0()).1
    }

    pub fn write_at(&self, node: &Node, now: DateTime<Utc>) -> (Lease, String) {
        let lease = self.ask(node, now).expect("a shard to write");
        assert_eq!(lease.output_to_score, None);
        let output = self.finish(node, &lease, now);
        (lease, output)
    }

    /// Hand in the text of a shard. Returns it.
    pub fn finish(&self, node: &Node, lease: &Lease, now: DateTime<Utc>) -> String {
        let output = text(lease.items_start, "text ");
        self.broker
            .store_output(&node.holder(), &lease.lease_id, output.as_bytes(), now)
            .unwrap();
        self.hand_in_at(node, lease, &output, &[], now);
        output
    }

    pub fn score(&self, node: &Node, output: &str, scores: &[f64]) {
        self.score_at(node, output, scores, t0());
    }

    pub fn score_at(&self, node: &Node, output: &str, scores: &[f64], now: DateTime<Utc>) -> Lease {
        let lease = self.ask(node, now).expect("a text to score");
        assert_eq!(lease.output_to_score, Some(sha256_hex(output.as_bytes())));
        self.hand_in_at(node, &lease, output, scores, now);
        lease
    }

    /// Pretend that a lease ended like this. It counts for `holder`.
    pub fn past(
        &self,
        holder: &str,
        at: (&str, u32),
        state: &str,
        scoring: bool,
        end: DateTime<Utc>,
    ) {
        let is_peer = !holder.contains('@');
        let worker = if is_peer { "somebody" } else { holder };
        let insert = "INSERT INTO leases (id, job_id, shard_index, worker_id, holder, worker_key,
                          runtime, quoted_ncu, reserved_ncu, granted_at, expires_at, state, scoring)
                      VALUES (hex(randomblob(8)), ?1, ?2, ?3, ?4, ?5, 'r', 1, 0, 0, ?6, ?7, ?8)";
        let (key, end) = (is_peer.then_some("key"), end.timestamp_millis());
        let row = params![at.0, at.1, worker, holder, key, end, state, scoring];
        self.db().execute(insert, row).unwrap();
    }

    /// Pretend that everybody who ever asked for work has done so again.
    pub fn stay_awake(&self, now: DateTime<Utc>) {
        let change = "UPDATE offers SET asked_at = ?1";
        let changed = self.db().execute(change, [now.timestamp_millis()]);
        assert_ne!(changed.unwrap(), 0);
    }

    pub fn open_case(&self, member: &Node) {
        let change = "UPDATE members SET open_cases = 1 WHERE id = ?1";
        assert_eq!(self.db().execute(change, [member.id()]).unwrap(), 1);
    }

    pub fn reserved(&self) -> f64 {
        let alice = self.broker.member_status(&self.alice.id(), t0());
        alice.unwrap().reserved_ncu
    }

    pub fn db(&self) -> Connection {
        Connection::open(self.dir.path().join("data/guild.db")).unwrap()
    }

    pub fn read<T: FromSql>(&self, query: &str) -> T {
        self.db().query_row(query, [], |row| row.get(0)).unwrap()
    }
}

/// Whether the broker says no, and why, instead of having no work.
pub fn refusal(answer: Result<Option<Lease>, BrokerError>) -> String {
    answer.unwrap_err().to_string()
}
