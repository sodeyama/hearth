//! Broker behavior specified in RFC-0002, with injected time and audit rolls.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use chrono::{DateTime, Duration, TimeZone, Utc};
use hearth_client::api::{JobStatus, Lease, LeaseRequest, PublicationClaim, SubmitJob};
use hearth_client::auth::{manifest_payload, sha256_hex};
use hearth_core::{
    EscrowStatus, Finding, Identity, LedgerError, PASS_RATE, Score, SecretKey, ShardReceipt,
    parse_manifest_toml,
};
use hearth_daemon::{
    Broker, BrokerError, BrokerPolicy, CaseFile, GuildConfig, LostVerdict, SignedRequest,
};
use tempfile::TempDir;

const GUILD: &str = "guild.test.example";
const CUDA: &str = "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";
const MLX: &str = "mlx@sha256:2222222222222222222222222222222222222222222222222222222222222222";

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 23, 0, 0, 0).unwrap()
}

/// A member and the key they sign with.
#[derive(Clone)]
struct Node {
    identity: Identity,
    key: SecretKey,
}

impl Node {
    fn new(name: &str, seed: u8) -> Self {
        let key = SecretKey::from_seed([seed; 32]);
        let identity = Identity::new(format!("github:{name}"), GUILD, key.public_key());
        Self { identity, key }
    }

    fn id(&self) -> String {
        self.identity.canonical_id()
    }
}

/// A Guild with one requester and four workers.
struct Fixture {
    dir: TempDir,
    broker: Broker,
    alice: Node,
    workers: [Node; 4],
}

#[derive(Clone, Copy, PartialEq)]
enum Audits {
    Never,
    Always,
}

fn config(dir: &TempDir, policy: BrokerPolicy) -> GuildConfig {
    GuildConfig {
        domain: GUILD.to_string(),
        listen: ([127, 0, 0, 1], 0).into(),
        data_dir: dir.path().to_path_buf(),
        approved_runtimes: vec![CUDA.to_string(), MLX.to_string()],
        policy,
        peers: vec![],
    }
}

fn guild_with(audits: Audits, policy: BrokerPolicy) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let roll = if audits == Audits::Always { 0.0 } else { 0.999 };
    let broker = Broker::with_dice(config(&dir, policy), move || Ok(roll)).unwrap();
    let alice = Node::new("alice", 1);
    let workers = [("w1", 2), ("w2", 3), ("w3", 4), ("w4", 5)].map(|(n, s)| Node::new(n, s));
    for node in workers.iter().chain([&alice]) {
        broker.add_member(node.identity.clone(), t0()).unwrap();
    }
    Fixture {
        dir,
        broker,
        alice,
        workers,
    }
}

fn guild(audits: Audits) -> Fixture {
    guild_with(audits, BrokerPolicy::default())
}

/// A manifest for `items` single-item shards at 1 NCU each.
fn manifest(name: &str, items: u32, extra: &str) -> String {
    format!(
        r#"
api_version = "hearth/v1alpha1"
kind = "AsyncJob"
[metadata]
name = "{name}"
author = "github:alice"
guild = "{GUILD}"
license = "MIT"
[artifact]
publish_target = "hf://alice/results"
publication_deadline_hours = 24
[workload]
primitive = "eval.shard"
runtimes = ["{CUDA}", "{MLX}"]
model_uri = "hf://org/model"
model_revision = "a09a35458c702b33eeacc393d103063234e8bc28"
dataset_uri = "hf://org/data"
dataset_sha256 = "{digest}"
dataset_items = {items}
[scheduling]
shard_size = 1
min_vram_gb = 16
ncu_per_shard = 1.0
spot_check_rate = 0.5
{extra}
"#,
        digest = "3".repeat(64),
    )
}

/// Four rollouts per item, each labeled by a verifier.
const SCORED: &str = r#"
[workload.verifier]
name = "hearth.verifiers.numeric_answer_v1"
answer_field = "target"
[workload.params]
rollouts_per_prompt = 4"#;

/// The same, checked by how likely the model is to write the text.
fn by_likelihood() -> String {
    format!("audit = \"likelihood\"{SCORED}")
}

/// Scores for texts that have nothing in common.
fn numbers(temperature: &[f64]) -> Vec<Score> {
    let score = |&temperature| Score::from([temperature, 0.0]);
    temperature.iter().map(score).collect()
}

/// Scores of the four rollouts of a text that the model wrote...
const FITTING: [f64; 4] = [-4.0, 1.0, -2.0, -6.0];
/// ...and of a text that somebody invented.
const INVENTED: [f64; 4] = [24.0, 9.0, 13.0, 17.0];

/// What every dataset item of a scored job expects.
const ANSWER: f64 = 42.0;

/// The honest output of a shard with one item, of which `passes` out of four
/// rollouts are right. `style` makes outputs differ that score the same.
fn scored(item: u32, passes: u32, style: &str) -> String {
    (0..4)
        .map(|rollout| {
            let passed = rollout < passes;
            let answer = if passed { 42 } else { 7 };
            format!(
                r#"{{"item":{item},"rollout":{rollout},"text":"{style}{answer}","finish_reason":"stop","passed":{passed}}}"#
            ) + "\n"
        })
        .collect()
}

fn offer(runtimes: &[&str]) -> LeaseRequest {
    LeaseRequest {
        runtimes: runtimes.iter().map(ToString::to_string).collect(),
        vram_gb: 24,
        primitives: vec![],
    }
}

fn uncertain<T: std::fmt::Debug>(result: Result<T, BrokerError>) -> BrokerError {
    let BrokerError::Uncertain(cause) = result.unwrap_err() else {
        panic!("the broker cannot know whether another copy succeeded");
    };
    *cause
}

/// A request that nobody has sent before.
fn signed(now: DateTime<Utc>) -> SignedRequest {
    static REQUESTS: AtomicU32 = AtomicU32::new(0);
    let number = REQUESTS.fetch_add(1, Ordering::Relaxed);
    SignedRequest {
        sha256: sha256_hex(&number.to_be_bytes()),
        signed_at: now,
    }
}

impl Fixture {
    fn submit_as(
        &self,
        node: &Node,
        text: &str,
        now: DateTime<Utc>,
    ) -> Result<JobStatus, BrokerError> {
        let request = SubmitJob {
            manifest: text.to_string(),
            signature: node.key.sign(&manifest_payload(GUILD, text)),
        };
        let answers = match parse_manifest_toml(text) {
            Ok(job) if job.workload.verifier.is_some() => {
                vec![ANSWER; job.workload.dataset_items as usize]
            }
            _ => vec![],
        };
        self.broker
            .submit_job(&node.identity, &request, &answers, now)
    }

    fn submit(&self, text: &str) -> String {
        self.submit_as(&self.alice, text, t0()).unwrap().job_id
    }

    fn lease(&self, node: &Node, now: DateTime<Utc>) -> Option<Lease> {
        self.broker
            .request_lease(&node.id(), &signed(now), &offer(&[CUDA, MLX]), now)
            .unwrap()
    }

    /// The ID of the lease that the broker gives out for this request.
    fn lease_for(
        &self,
        node: &Node,
        request: &SignedRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<String>, BrokerError> {
        let lease = self
            .broker
            .request_lease(&node.id(), request, &offer(&[CUDA]), now)?;
        Ok(lease.map(|lease| lease.lease_id))
    }

    /// Lease shards until one belongs to `job`, and give the others back.
    fn lease_of(&self, node: &Node, job: &str, now: DateTime<Utc>) -> Lease {
        let mut others = vec![];
        let lease = loop {
            let lease = self.lease(node, now).expect("a shard of the job");
            if lease.job_id == job {
                break lease;
            }
            others.push(lease);
        };
        for other in &others {
            self.give_up(node, other, now);
        }
        lease
    }

    fn receipt(&self, node: &Node, lease: &Lease, output: &str) -> ShardReceipt {
        let passes = output.matches(r#""passed":true"#).count();
        let metrics = match lease.workload.verifier {
            Some(_) => BTreeMap::from([(PASS_RATE.to_string(), passes as f64 / 4.0)]),
            None => BTreeMap::new(),
        };
        ShardReceipt {
            lease_id: lease.lease_id.clone(),
            job_id: lease.job_id.clone(),
            shard_index: lease.shard_index,
            worker: node.identity.clone(),
            runtime: lease.runtime.clone(),
            output_sha256: sha256_hex(output.as_bytes()),
            metrics,
            scores: vec![],
            signature: String::new(),
        }
        .signed(&node.key)
    }

    fn finish(&self, node: &Node, lease: &Lease, output: &str, now: DateTime<Utc>) {
        self.broker
            .store_output(&node.id(), &lease.lease_id, output.as_bytes(), now)
            .unwrap();
        let receipt = self.receipt(node, lease, output);
        self.broker
            .submit_receipt(&node.id(), &lease.lease_id, &receipt, now)
            .unwrap();
    }

    fn give_up(&self, node: &Node, lease: &Lease, now: DateTime<Utc>) {
        self.broker
            .release_lease(&node.id(), &lease.lease_id, &signed(now), now)
            .unwrap();
    }

    fn cancel(&self, job: &str) -> JobStatus {
        self.broker
            .cancel_job(&self.alice.id(), job, &signed(t0()), t0())
            .unwrap()
    }

    /// Lease the next shard and complete it with `output`.
    fn work(&self, node: &Node, output: &str, now: DateTime<Utc>) {
        let lease = self.lease(node, now).expect("a shard to work on");
        self.finish(node, &lease, output, now);
    }

    /// A receipt that claims these scores for the text of a scoring lease.
    fn scoring_receipt(&self, node: &Node, lease: &Lease, scores: &[f64]) -> ShardReceipt {
        let running = lease.expires_at - Duration::seconds(1);
        let file = self
            .broker
            .output_to_score(&node.id(), &lease.lease_id, running);
        let output = std::fs::read_to_string(file.unwrap().0).unwrap();
        let mut receipt = self.receipt(node, lease, &output);
        assert_eq!(lease.output_to_score.as_ref(), Some(&receipt.output_sha256));
        receipt.scores = numbers(scores);
        receipt.signed(&node.key)
    }

    /// Lease the text of another worker and claim these scores for it.
    fn score(&self, node: &Node, scores: &[f64], now: DateTime<Utc>) {
        let lease = self.lease(node, now).expect("a text to score");
        let receipt = self.scoring_receipt(node, &lease, scores);
        self.broker
            .submit_receipt(&node.id(), &lease.lease_id, &receipt, now)
            .unwrap();
    }

    /// Open a case against `node`. This takes a Guild that audits its result.
    fn lose_a_verdict(&self, node: &Node, others: [&Node; 2]) {
        let before = self.open_cases(node);
        self.submit(&manifest(&format!("lost by {}", node.id()), 1, ""));
        self.work(node, "forged", t0());
        for other in others {
            self.work(other, "genuine", t0());
        }
        assert_eq!(self.open_cases(node), before + 1);
    }

    fn balance(&self, node: &Node, now: DateTime<Utc>) -> f64 {
        self.broker
            .member_status(&node.id(), now)
            .unwrap()
            .balance_ncu
    }

    fn open_cases(&self, node: &Node) -> u32 {
        self.broker
            .member_status(&node.id(), t0())
            .unwrap()
            .open_cases
    }

    /// NCU that Alice has promised to workers.
    fn reserved(&self) -> f64 {
        let alice = self.broker.member_status(&self.alice.id(), t0());
        alice.unwrap().reserved_ncu
    }

    fn status(&self, job_id: &str) -> JobStatus {
        self.broker.job_status(job_id).unwrap()
    }

    /// Run every check that is due with the same result.
    fn check(&self, finding: &Finding, now: DateTime<Utc>) -> usize {
        let due = self.broker.due_checks(now).unwrap();
        for due in &due {
            let recorded = self.broker.record_finding(due, finding.clone(), now);
            assert!(recorded.unwrap().is_some());
        }
        due.len()
    }

    fn report(&self, job: &str, report: PublicationClaim, now: DateTime<Utc>) {
        self.broker
            .claim_publication(&self.alice.id(), job, &signed(now), &report, now)
            .unwrap();
    }

    /// How many requests the broker remembers.
    fn known_requests(&self) -> u32 {
        let db = rusqlite::Connection::open(self.dir.path().join("guild.db")).unwrap();
        db.query_row("SELECT COUNT(*) FROM requests", [], |row| row.get(0))
            .unwrap()
    }

    fn active_leases(&self, node: &Node) -> u32 {
        self.leases_of(node, "active")
    }

    fn leases_of(&self, node: &Node, state: &str) -> u32 {
        let db = rusqlite::Connection::open(self.dir.path().join("guild.db")).unwrap();
        let count = "SELECT COUNT(*) FROM leases WHERE worker_id = ?1 AND state = ?2";
        let of_node = [node.id(), state.to_string()];
        db.query_row(count, of_node, |row| row.get(0)).unwrap()
    }

    /// Run a one-shard job to the point where it can be published.
    fn closed_job(&self) -> (String, String) {
        let job = self.submit(&manifest("job", 1, ""));
        self.work(&self.workers[0], "result", t0());
        self.broker.tick(t0()).unwrap();
        (job, sha256_hex(b"result"))
    }
}

fn claim(sha256: &str) -> PublicationClaim {
    PublicationClaim {
        revision: "0123456789abcdef0123456789abcdef01234567".to_string(),
        path: "data/artifact.jsonl".to_string(),
        sha256: sha256.to_string(),
    }
}

fn close_to(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

// ---- The whole lifecycle ----------------------------------------------------

#[test]
fn a_job_runs_from_submission_to_settled_escrow() {
    let f = guild(Audits::Never);
    let [w1, w2, ..] = &f.workers;
    let job = f.submit(&manifest("job", 3, ""));
    // 3 shards * 1 NCU * 1.5 expected executions * 0.25
    assert!(close_to(f.balance(&f.alice, t0()), -1.125));

    // Finish out of order; the artifact must still be in shard order.
    let first = f.lease(w1, t0()).unwrap();
    let second = f.lease(w2, t0()).unwrap();
    assert_eq!((first.shard_index, second.shard_index), (0, 1));
    assert_eq!((second.items_start, second.items_end), (1, 2));
    f.finish(w2, &second, "B", t0());
    f.finish(w1, &first, "A", t0());
    f.work(w1, "C", t0());
    assert!(f.lease(w1, t0()).is_none());

    f.broker.tick(t0()).unwrap();
    let status = f.status(&job);
    assert_eq!((status.shards.verified, status.shards.audited), (3, 0));
    assert_eq!(status.artifact_sha256, Some(sha256_hex(b"ABC")));
    let published: Vec<u8> = f
        .broker
        .artifact_files(&job)
        .unwrap()
        .iter()
        .flat_map(|path| std::fs::read(path).unwrap())
        .collect();
    assert_eq!(published, b"ABC");

    f.broker
        .claim_publication(
            &f.alice.id(),
            &job,
            &signed(t0()),
            &claim(&sha256_hex(b"ABC")),
            t0(),
        )
        .unwrap();
    assert_eq!(f.broker.claimed_publications().unwrap().len(), 1);
    let settled = f.broker.confirm_publication(&job, t0()).unwrap();
    assert_eq!(settled.escrow.status, EscrowStatus::Settled);
    assert!(f.broker.claimed_publications().unwrap().is_empty());

    // Every credit is matched by a debit.
    assert!(close_to(f.balance(w1, t0()), 2.0));
    assert!(close_to(f.balance(w2, t0()), 1.0));
    assert!(close_to(f.balance(&f.alice, t0()), -3.0));
}

#[test]
fn state_survives_a_restart() {
    let f = guild(Audits::Never);
    let job = f.submit(&manifest("job", 1, SCORED));
    let lease = f.lease(&f.workers[0], t0()).unwrap();
    let Fixture {
        dir,
        broker,
        alice,
        workers,
    } = f;
    let config = broker.config().clone();
    drop(broker);

    let f = Fixture {
        broker: Broker::with_dice(config, || Ok(0.999)).unwrap(),
        dir,
        alice,
        workers,
    };
    f.finish(&f.workers[0], &lease, &scored(0, 2, ""), t0());
    assert_eq!(f.status(&job).shards.verified, 1);
    assert!(f.dir.path().join("guild.db").exists());
}

// ---- Submission -------------------------------------------------------------

#[test]
fn submission_enforces_guild_policy() {
    let f = guild(Audits::Never);
    let good = manifest("job", 1, "");
    let refused = |from: &str, to: &str| {
        assert!(good.contains(from));
        let text = good.replace(from, to);
        match f.submit_as(&f.alice, &text, t0()) {
            Err(BrokerError::Invalid(message)) => message,
            other => panic!("expected a policy error, got {other:?}"),
        }
    };
    assert!(refused(MLX, &format!("rogue@sha256:{}", "9".repeat(64))).contains("not approved"));
    assert!(refused("author = \"github:alice\"", "author = \"github:w1\"").contains("author"));
    assert!(refused(GUILD, "guild.other.example").contains("guild"));
    assert!(refused("ncu_per_shard = 1.0", "ncu_per_shard = 1000.0").contains("ncu_per_shard"));
    assert!(refused("dataset_items = 1", "dataset_items = 999999").contains("shards"));

    // Someone else's signature, even a member's, does not authorize the job.
    let stolen = SubmitJob {
        signature: f.workers[0].key.sign(&manifest_payload(GUILD, &good)),
        manifest: good.clone(),
    };
    assert!(matches!(
        f.broker.submit_job(&f.alice.identity, &stolen, &[], t0()),
        Err(BrokerError::Unauthorized(_))
    ));
    assert_eq!(f.balance(&f.alice, t0()), 0.0);

    // Replaying a submission must not lock a second escrow.
    f.submit(&good);
    let balance = f.balance(&f.alice, t0());
    assert!(matches!(
        f.submit_as(&f.alice, &good, t0()),
        Err(BrokerError::Conflict(_))
    ));
    assert_eq!(f.balance(&f.alice, t0()), balance);
}

#[test]
fn handles_and_keys_belong_to_one_member() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0].identity;
    let same_key = Identity::new("github:other", GUILD, &w1.public_key);
    let another_key = Node::new("x", 99).key.public_key();
    let same_handle = Identity::new(&w1.handle, GUILD, &another_key);
    let another_case = Identity::new(w1.handle.replace('w', "W"), GUILD, &another_key);
    assert_ne!(another_case.handle, w1.handle);
    for duplicate in [same_key, same_handle, another_case] {
        assert!(matches!(
            f.broker.add_member(duplicate, t0()),
            Err(BrokerError::Conflict(_))
        ));
    }
}

// ---- Leasing ----------------------------------------------------------------

#[test]
fn workers_only_get_shards_they_can_and_will_run() {
    let f = guild(Audits::Never);
    f.submit(&manifest("job", 1, ""));
    let id = f.workers[0].id();
    let ask = |offer: &LeaseRequest| {
        let lease = f.broker.request_lease(&id, &signed(t0()), offer, t0());
        lease.unwrap()
    };

    assert!(ask(&offer(&["other@sha256:x"])).is_none());
    assert!(
        ask(&LeaseRequest {
            vram_gb: 8,
            ..offer(&[CUDA])
        })
        .is_none()
    );
    let rollouts_only = vec![hearth_core::WorkloadPrimitive::RlRollout];
    assert!(
        ask(&LeaseRequest {
            primitives: rollouts_only,
            ..offer(&[CUDA])
        })
        .is_none()
    );

    // The worker's own order of preference decides between equivalent runtimes.
    assert_eq!(ask(&offer(&[MLX, CUDA])).unwrap().runtime, MLX);
}

#[test]
fn a_runtime_that_the_guild_dropped_gets_no_more_shards() {
    let ask = |broker: &Broker, node: &Node, runtimes: &[&str]| {
        let lease = broker.request_lease(&node.id(), &signed(t0()), &offer(runtimes), t0());
        lease.unwrap().map(|lease| lease.runtime)
    };
    let f = guild(Audits::Never);
    f.submit(&manifest("job", 2, ""));
    let [w1, w2, ..] = &f.workers;
    assert_eq!(ask(&f.broker, w1, &[CUDA]).as_deref(), Some(CUDA));

    let mut config = f.broker.config().clone();
    config.approved_runtimes = vec![MLX.to_string()];
    drop(f.broker);
    let broker = Broker::open(config).unwrap();
    assert_eq!(ask(&broker, w2, &[CUDA]), None);
    assert_eq!(ask(&broker, w2, &[CUDA, MLX]).as_deref(), Some(MLX));
}

#[test]
fn an_expired_lease_frees_the_shard_and_its_receipt_is_refused() {
    let f = guild(Audits::Never);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, ""));
    let stale = f.lease(w1, t0()).unwrap();
    assert!(f.lease(w2, t0()).is_none());

    let later = t0() + Duration::seconds(300);
    let fresh = f.lease(w2, later).unwrap();
    assert_ne!(fresh.lease_id, stale.lease_id);
    let upload = f
        .broker
        .store_output(&w1.id(), &stale.lease_id, b"late", later);
    assert!(matches!(upload, Err(BrokerError::Conflict(_))));
    f.finish(w2, &fresh, "ok", later);
    assert!(close_to(f.balance(w2, later), 1.0));
    assert_eq!(f.balance(w1, later), 0.0);
}

#[test]
fn renewal_extends_a_lease_up_to_the_hard_limit() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    f.submit(&manifest("job", 1, ""));
    let lease = f.lease(w1, t0()).unwrap();
    let limit = t0() + Duration::seconds(7_200);

    let mut now = t0();
    let mut expires_at = lease.expires_at;
    while expires_at < limit {
        now = expires_at - Duration::seconds(1);
        expires_at = f
            .broker
            .renew_lease(&w1.id(), &lease.lease_id, &signed(now), now)
            .unwrap();
        assert!(expires_at <= limit);
    }
    assert!(now < limit);
    let renewed = f
        .broker
        .renew_lease(&w1.id(), &lease.lease_id, &signed(limit), limit);
    assert!(matches!(renewed, Err(BrokerError::Conflict(_))));
}

#[test]
fn a_shard_that_keeps_failing_is_abandoned_and_collateral_released() {
    let f = guild(Audits::Never);
    let [w1, w2, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 1, ""));
    for node in [w1, w1, w2, w2, w3] {
        let lease = f.lease(node, t0()).unwrap();
        f.give_up(node, &lease, t0());
    }
    assert!(f.lease(w4, t0()).is_none());
    let status = f.status(&job);
    assert_eq!(status.shards.failed, 1);
    assert!(status.closed_at.is_some());
    assert_eq!(status.escrow.status, EscrowStatus::Released);
    assert!(close_to(f.balance(&f.alice, t0()), 0.0));
}

/// Whether its machine is broken or it wants to do harm.
#[test]
fn whoever_only_gives_up_is_kept_away_from_a_job_for_an_hour() {
    for gives_back in [true, false] {
        // An hour is an hour, however long a returned lease would have lasted.
        let policy = BrokerPolicy {
            lease_secs: if gives_back { 7_200 } else { 300 },
            ..BrokerPolicy::default()
        };
        let f = guild_with(Audits::Never, policy);
        let [w1, w2, ..] = &f.workers;
        let job = f.submit(&manifest("job", 6, ""));
        f.work(w2, "x", t0());
        let mut now = t0() + Duration::hours(30);
        f.work(w2, "x", now);
        let mut shards = vec![];
        while let Some(lease) = f.lease(w1, now) {
            shards.push(lease.shard_index);
            assert!(shards.len() < 100);
            if gives_back {
                f.give_up(w1, &lease, now);
            } else {
                now = lease.expires_at;
            }
        }
        assert_eq!(shards, [2, 3, 4]);
        assert_eq!(f.status(&job).given_up, 3);

        // Only this job has had enough of that worker, and not forever.
        let other = f.submit(&manifest("other", 1, ""));
        let lease = f.lease(w1, now).unwrap();
        assert_eq!(lease.job_id, other);
        f.finish(w1, &lease, "x", now);
        if gives_back {
            assert!(f.lease(w1, now + Duration::minutes(59)).is_none());
        }
        let later = now + Duration::minutes(61);
        assert_eq!(f.lease(w1, later).unwrap().job_id, job);

        for _ in 0..3 {
            f.work(w2, "x", later);
        }
        assert_eq!(f.status(&job).shards.verified, 5);
    }
}

/// Mallory gives up a shard, holds on to it until that is forgotten, and gives
/// it up again. Bob asks the whole time.
#[test]
fn nobody_gets_the_same_shard_back_all_the_time() {
    let f = guild(Audits::Never);
    let [mallory, bob, ..] = &f.workers;
    f.submit(&manifest("job", 1, ""));
    let first = f.lease(mallory, t0()).unwrap();
    f.give_up(mallory, &first, t0());
    // Once is an accident, such as a restart of the machine.
    let held = f.lease(mallory, t0()).unwrap();
    let mut now = t0();
    for _ in 0..29 {
        now += Duration::minutes(4);
        assert!(f.lease(bob, now).is_none());
        let renewed = f
            .broker
            .renew_lease(&mallory.id(), &held.lease_id, &signed(now), now);
        renewed.unwrap();
    }
    f.give_up(mallory, &held, now);
    assert!(f.lease(mallory, now + Duration::minutes(59)).is_none());
    assert!(f.lease(bob, now).is_some());
}

/// The same, but nobody else wants the shard for an hour.
#[test]
fn a_shard_comes_back_to_whoever_gave_it_up() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    f.submit(&manifest("job", 1, ""));
    for _ in 0..2 {
        let lease = f.lease(w1, t0()).unwrap();
        f.give_up(w1, &lease, t0());
    }
    assert!(f.lease(w1, t0() + Duration::minutes(59)).is_none());
    f.work(w1, "x", t0() + Duration::minutes(60));
}

/// Without an audit in time, the result of her friend would pass as it is.
#[test]
fn nobody_can_hold_on_to_a_rerun_until_its_window_ends() {
    let f = guild(Audits::Always);
    let [friend, mallory, bob, _] = &f.workers;
    f.submit(&manifest("job", 1, ""));
    f.work(friend, "invented", t0());
    for _ in 0..2 {
        let lease = f.lease(mallory, t0()).unwrap();
        f.give_up(mallory, &lease, t0());
    }
    assert!(f.lease(mallory, t0()).is_none());
    f.work(bob, "honest", t0());
}

/// Mallory has all the time in the world, because the job runs for days.
#[test]
fn it_takes_two_workers_to_fail_a_shard() {
    let f = guild(Audits::Never);
    let [mallory, bob, carol, _] = &f.workers;
    let job = f.submit(&manifest("job", 6, ""));
    let give_up_everything = |node: &Node, now| {
        while let Some(lease) = f.lease(node, now) {
            f.give_up(node, &lease, now);
        }
    };
    let mut now = t0();
    for hour in 0..72 {
        // Bob needs most of a day for each shard.
        if hour % 20 == 0 {
            f.work(bob, "x", now);
        }
        give_up_everything(mallory, now);
        now += Duration::hours(1);
    }
    let status = f.status(&job);
    assert_eq!((status.shards.verified, status.shards.failed), (4, 0));
    assert!(status.given_up > 10);

    // With a second opinion, the job ends.
    for _ in 0..4 {
        now += Duration::hours(1);
        give_up_everything(carol, now);
    }
    let status = f.status(&job);
    assert_eq!((status.shards.open, status.shards.failed), (0, 2));
}

/// Being wrong about a shard counts as well as giving it up.
#[test]
fn a_mistake_and_giving_up_do_not_add_up_to_two_workers() {
    let policy = BrokerPolicy {
        max_failed_attempts: 2,
        ..BrokerPolicy::default()
    };
    let f = guild_with(Audits::Always, policy);
    let [mallory, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    let lease = f.lease(mallory, t0()).unwrap();
    f.give_up(mallory, &lease, t0());
    let now = t0() + Duration::minutes(61);
    f.work(mallory, &scored(0, 4, "invented "), now);
    f.score(w2, &INVENTED, now);
    f.score(w3, &INVENTED, now);
    let shards = f.status(&job).shards;
    assert_eq!((shards.open, shards.failed), (1, 0));
    f.work(w2, &scored(0, 2, ""), now);
}

/// Nobody else is there to give a second opinion, or to take over.
#[test]
fn a_job_that_only_one_worker_tries_still_ends() {
    #[derive(PartialEq)]
    enum Bob {
        NeverCame,
        LeftTheGuild,
        LeftTheJob,
        WorksElsewhere,
    }
    for (bob, hours) in [
        (Bob::NeverCame, 4),
        (Bob::LeftTheGuild, 4),
        (Bob::LeftTheJob, 24),
        (Bob::WorksElsewhere, 24),
    ] {
        let policy = BrokerPolicy {
            overdraft_limit_ncu: -1_000.0,
            ..BrokerPolicy::default()
        };
        let f = guild_with(Audits::Never, policy);
        let [w1, w2, ..] = &f.workers;
        if bob == Bob::LeftTheGuild {
            f.submit(&manifest("old", 1, ""));
            f.work(w2, "x", t0());
        }
        let begin = t0() + Duration::hours(30);
        let submit = |name, items, now| {
            let text = manifest(name, items, "");
            f.submit_as(&f.alice, &text, now).unwrap().job_id
        };
        let job = submit("job", 2, begin);
        f.work(if bob == Bob::LeftTheJob { w2 } else { w1 }, "x", begin);
        let mut now = begin;
        while f.status(&job).closed_at.is_none() {
            assert!(now < begin + Duration::days(3));
            let lease = f.lease(w1, now).unwrap();
            assert_eq!(lease.job_id, job);
            if bob == Bob::WorksElsewhere {
                if now == begin {
                    submit("other", 100, now + Duration::seconds(1));
                }
                f.work(w2, "x", now);
            }
            f.give_up(w1, &lease, now);
            now += Duration::hours(1);
        }
        let status = f.status(&job);
        assert_eq!((status.shards.verified, status.shards.failed), (1, 1));
        let waited = (status.closed_at.unwrap() - begin).num_hours();
        assert!((hours..=hours + 2).contains(&waited), "{waited}");
    }
}

#[test]
fn an_honest_worker_with_a_flaky_machine_keeps_its_job() {
    let policy = BrokerPolicy {
        overdraft_limit_ncu: -1_000.0,
        ..BrokerPolicy::default()
    };
    let f = guild_with(Audits::Never, policy);
    let [w1, w2, ..] = &f.workers;
    let job = f.submit(&manifest("job", 41, ""));
    let mut now = t0();
    f.work(w2, "x", now);
    let mut attempts = 0;
    // It fails twice in a row out of ten times. The last few shards may have to
    // wait, because each of them failed twice.
    while f.status(&job).shards.verified < 37 {
        let lease = f.lease(w1, now).expect("no reason to wait");
        if attempts % 10 < 2 {
            f.give_up(w1, &lease, now);
        } else {
            f.finish(w1, &lease, "x", now);
        }
        attempts += 1;
        now += Duration::seconds(60);
    }
    assert_eq!((attempts, f.status(&job).given_up), (46, 10));
}

/// Only results of the last hour, and only those that were not wrong.
#[test]
fn not_every_result_makes_up_for_giving_up() {
    let policy = BrokerPolicy {
        lease_secs: 7_200,
        ..BrokerPolicy::default()
    };
    let old = |f: &Fixture, node: &Node| {
        f.work(node, "x", t0());
        f.work(&f.workers[1], "x", t0());
        t0() + Duration::minutes(61)
    };
    let wrong = |f: &Fixture, node: &Node| {
        f.work(node, &scored(0, 4, "invented "), t0());
        f.score(&f.workers[1], &INVENTED, t0());
        f.score(&f.workers[2], &INVENTED, t0());
        t0()
    };
    let recent = |f: &Fixture, node: &Node| {
        f.work(node, "x", t0());
        f.work(&f.workers[1], "x", t0());
        t0() + Duration::minutes(59)
    };
    type Begin<'a> = &'a dyn Fn(&Fixture, &Node) -> DateTime<Utc>;
    let cases: [(Audits, String, Begin<'_>, u32); 3] = [
        (Audits::Never, String::new(), &old, 3),
        (Audits::Always, by_likelihood(), &wrong, 3),
        (Audits::Never, String::new(), &recent, 4),
    ];
    for (audits, extra, begin, expected) in cases {
        let f = guild_with(audits, policy.clone());
        let mallory = &f.workers[0];
        let job = f.submit(&manifest("job", 9, &extra));
        let now = begin(&f, mallory);
        while let Some(lease) = f.lease(mallory, now) {
            f.give_up(mallory, &lease, now);
        }
        assert_eq!(f.status(&job).given_up, expected);
    }
}

/// The first shards of the job have prompts that exceed the memory.
#[test]
fn shards_that_nobody_can_run_do_not_hold_up_the_others() {
    // Three would be a reason to let somebody else try, if there is anybody.
    for (alone, bad) in [(false, 2), (true, 5)] {
        let f = guild(Audits::Never);
        let [w1, w2, ..] = &f.workers;
        let mut now = t0();
        if !alone {
            f.submit(&manifest("other", 1, ""));
            f.work(w2, "x", now);
        }
        let job = f.submit(&manifest("job", 12, ""));
        while f.status(&job).shards.verified < 12 - bad {
            match f.lease(w1, now) {
                Some(lease) if lease.shard_index < bad => f.give_up(w1, &lease, now),
                Some(lease) => f.finish(w1, &lease, "x", now),
                None => panic!("nothing to do at {now}"),
            }
            now += Duration::seconds(60);
        }
        assert_eq!(now - t0(), Duration::minutes(12));
    }
}

/// Mallory would do her best for an audit, and only for that.
#[test]
fn being_kept_away_from_a_job_does_not_reveal_an_audit() {
    let f = guild(Audits::Always);
    let [mallory, w2, w3, _] = &f.workers;
    f.submit(&manifest("job", 5, ""));
    let running = f.lease(w2, t0()).unwrap();
    for _ in 0..3 {
        let lease = f.lease(mallory, t0()).unwrap();
        f.give_up(mallory, &lease, t0());
    }
    f.finish(w2, &running, "x", t0());
    assert!(f.lease(mallory, t0()).is_none());
    assert_eq!(f.lease(w3, t0()).unwrap().shard_index, running.shard_index);
}

/// The window of an audit does not wait for the first tries of other shards.
#[test]
fn audits_are_in_order_however_often_a_shard_failed() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    f.submit(&manifest("job", 2, ""));
    let lease = f.lease(w1, t0()).unwrap();
    f.give_up(w1, &lease, t0());
    let [second, first] = [w1, w2].map(|node| (node, f.lease(node, t0()).unwrap()));
    assert_eq!((first.1.shard_index, second.1.shard_index), (0, 1));
    for (node, lease) in [first, second] {
        f.finish(node, &lease, "x", t0());
    }
    assert_eq!(f.lease(w3, t0()).unwrap().shard_index, 0);
}

#[test]
fn a_limit_that_one_worker_could_reach_is_refused() {
    for (max_failed_attempts, valid) in [(0, false), (1, false), (2, true)] {
        let dir = tempfile::tempdir().unwrap();
        let policy = BrokerPolicy {
            max_failed_attempts,
            ..BrokerPolicy::default()
        };
        assert_eq!(Broker::open(config(&dir, policy)).is_ok(), valid);
    }
}

#[test]
fn leases_stop_when_the_requester_cannot_pay_for_them() {
    let policy = BrokerPolicy {
        overdraft_limit_ncu: -3.0,
        ..BrokerPolicy::default()
    };
    let f = guild_with(Audits::Never, policy);
    let [w1, w2, ..] = &f.workers;
    // Collateral of 1.5 NCU leaves room for one lease, not two.
    let job = f.submit(&manifest("job", 4, ""));
    let running = f.lease(w1, t0()).unwrap();
    assert!(f.lease(w2, t0()).is_none());
    assert!(close_to(f.reserved(), 2.0));

    // Not having to pay for an audit does not free enough credit...
    f.finish(w1, &running, "x", t0());
    assert!(f.lease(w2, t0()).is_none());

    // ...but contributing does.
    let bobs = manifest("bobs", 1, "").replace("github:alice", "github:w3");
    f.submit_as(&f.workers[2], &bobs, t0()).unwrap();
    f.work(&f.alice, "y", t0());
    assert_eq!(f.lease(w2, t0()).unwrap().job_id, job);
}

#[test]
fn contributors_go_first_and_waiting_catches_up() {
    let f = guild(Audits::Never);
    let [w1, bob, ..] = &f.workers;
    f.submit(&manifest("alices", 4, ""));
    f.work(bob, "x", t0()); // Bob earns credit from Alice's job.

    let bobs = manifest("bobs", 1, "").replace("github:alice", "github:w2");
    let bobs = f.submit_as(bob, &bobs, t0()).unwrap().job_id;
    let first = f.lease(w1, t0()).unwrap();
    assert_eq!(first.job_id, bobs);
    f.broker
        .release_lease(&w1.id(), &first.lease_id, &signed(t0()), t0())
        .unwrap();

    // Half a day of waiting outweighs Bob's lead of a few NCU.
    let f = guild(Audits::Never);
    let [w1, bob, ..] = &f.workers;
    f.submit(&manifest("paid", 1, ""));
    f.work(bob, "x", t0());
    let old = f.submit(&manifest("alices", 1, ""));
    let later = t0() + Duration::hours(12);
    let bobs = manifest("bobs", 1, "").replace("github:alice", "github:w2");
    f.submit_as(bob, &bobs, later).unwrap();
    assert!(f.balance(bob, later) > f.balance(&f.alice, later));
    assert_eq!(f.lease(w1, later).unwrap().job_id, old);
}

#[test]
fn a_worker_cannot_hoard_leases() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    f.submit(&manifest("job", 12, ""));
    for _ in 0..8 {
        assert!(f.lease(w1, t0()).is_some());
    }
    let ninth = f.lease_for(w1, &signed(t0()), t0());
    assert!(matches!(ninth, Err(BrokerError::Conflict(_))));
}

#[test]
fn a_copy_of_a_request_takes_no_second_lease() {
    let f = guild(Audits::Never);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 5, ""));
    let request = signed(t0());
    let lease = f.lease_for(w1, &request, t0()).unwrap();
    assert!(lease.is_some());
    // Whoever comes second gets to know the lease. It can be the worker.
    let minute_later = t0() + Duration::seconds(60);
    for now in [t0(), t0() + Duration::seconds(30), minute_later] {
        assert_eq!(f.lease_for(w1, &request, now).unwrap(), lease);
    }
    // The copies took nothing, and a new request gets another lease.
    let next = f.lease_for(w1, &signed(t0()), t0()).unwrap();
    assert!(next.is_some() && next != lease);
    assert_eq!(f.active_leases(w1), 2);

    // Nor does a copy take the shard again after the worker gave it back.
    let given_back = f
        .broker
        .release_lease(&w1.id(), &lease.unwrap(), &signed(t0()), t0());
    given_back.unwrap();
    f.lease_for(w1, &request, t0()).unwrap();
    assert_eq!(f.active_leases(w1), 1);
    assert!(f.lease(w2, t0()).is_some());
}

#[test]
fn a_copy_of_a_request_takes_no_work_that_came_later() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    let early = signed(t0());
    assert_eq!(f.lease_for(w1, &early, t0()).unwrap(), None);
    f.submit(&manifest("job", 12, ""));
    assert_eq!(f.lease_for(w1, &early, t0()).unwrap(), None);

    // This request comes too early as well, because the worker has its hands full.
    let leases: Vec<_> = (0..8).map(|_| f.lease(w1, t0()).unwrap()).collect();
    let ninth = signed(t0());
    let refused = f.lease_for(w1, &ninth, t0());
    assert!(matches!(refused, Err(BrokerError::Conflict(_))));
    f.finish(w1, &leases[0], "done", t0());
    let copy = f.lease_for(w1, &ninth, t0());
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
    assert_eq!(f.active_leases(w1), 7);
    assert!(f.lease_for(w1, &signed(t0()), t0()).unwrap().is_some());
}

#[test]
fn requests_from_the_future_do_not_fill_the_disk() {
    let f = guild(Audits::Never);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, ""));
    let early = |node: &Node, ahead| {
        let request = signed(t0() + ahead);
        f.broker.remember_early(&node.id(), &request, t0()).unwrap();
        request
    };
    early(w1, Duration::days(1));
    assert_eq!(f.known_requests(), 1);
    early(w1, Duration::days(1) + Duration::milliseconds(1));
    assert_eq!(f.known_requests(), 1);

    let db = rusqlite::Connection::open(f.dir.path().join("guild.db")).unwrap();
    let many = "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9998)
        INSERT INTO requests (sha256, signed_at, early_from) SELECT i, ?1, ?2 FROM n";
    let in_an_hour = (t0() + Duration::hours(1)).timestamp_millis();
    db.execute(many, (in_an_hour, w1.id())).unwrap();
    for _ in 0..3 {
        early(w1, Duration::hours(1));
    }
    assert_eq!(f.known_requests(), 10_000);
    // The limit of one member is not the limit of another, and nobody has to stop working.
    let request = early(w2, Duration::hours(1));
    let copy = f.lease_for(w2, &request, request.signed_at);
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
    assert!(f.lease(w1, t0()).is_some());
    // The space is free again after a day.
    let next_day = t0() + Duration::days(1) + Duration::seconds(121);
    f.broker.tick(next_day).unwrap();
    assert_eq!(f.known_requests(), 0);
}

#[test]
fn a_copy_of_a_renewal_does_not_extend_the_lease() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    f.submit(&manifest("job", 1, ""));
    let lease = f.lease(w1, t0()).unwrap();
    let renew = |request: &SignedRequest, now| {
        f.broker
            .renew_lease(&w1.id(), &lease.lease_id, request, now)
    };
    let request = signed(t0() + Duration::seconds(10));
    let end = renew(&request, t0() + Duration::seconds(10)).unwrap();
    assert!(end > lease.expires_at);
    let later = t0() + Duration::seconds(70);
    assert_eq!(renew(&request, later).unwrap(), end);
    assert!(renew(&signed(later), later).unwrap() > end);

    f.give_up(w1, &lease, later);
    let copy = renew(&request, later);
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
}

#[test]
fn a_copy_neither_cancels_a_job_nor_gives_back_a_lease() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    let job = f.submit(&manifest("job", 2, ""));
    let lease = f.lease(w1, t0()).unwrap();
    let release = |request: &SignedRequest, now| {
        f.broker
            .release_lease(&w1.id(), &lease.lease_id, request, now)
    };
    let cancel = |request: &SignedRequest, now| {
        let status = f.broker.cancel_job(&f.alice.id(), &job, request, now);
        status.map(|status| status.cancelled)
    };
    // One that was held back for more than a minute comes too late.
    let request = signed(t0());
    let late = t0() + Duration::milliseconds(60_001);
    let held_back = release(&request, late);
    assert!(matches!(uncertain(held_back), BrokerError::Unauthorized(_)));
    let held_back = cancel(&request, late);
    assert!(matches!(uncertain(held_back), BrokerError::Unauthorized(_)));
    assert_eq!(f.active_leases(w1), 1);
    assert!(!f.status(&job).cancelled);

    // Neither does one that was refused because it came too early.
    let early = signed(t0() + Duration::hours(1));
    f.broker.remember_early(&w1.id(), &early, t0()).unwrap();
    let copy = release(&early, early.signed_at);
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
    assert!(!cancel(&early, early.signed_at).unwrap());
    assert_eq!(f.active_leases(w1), 1);

    // Its copy does not repeat what a request did, but tells a requester how it ended.
    release(&request, t0()).unwrap();
    let copy = release(&request, t0());
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
    let request = signed(t0());
    assert!(cancel(&request, t0()).unwrap());
    assert!(cancel(&request, t0()).unwrap());
    let again = cancel(&signed(t0()), t0());
    assert!(matches!(again, Err(BrokerError::Conflict(_))));
}

#[test]
fn a_copy_of_a_request_gains_nothing_by_waiting() {
    let Fixture {
        dir,
        broker,
        workers: [w1, ..],
        alice,
    } = guild(Audits::Never);
    let id = w1.id();
    let ask = |broker: &Broker, request: &SignedRequest, now| {
        let lease = broker.request_lease(&id, request, &offer(&[CUDA]), now);
        lease.map(|lease| lease.map(|lease| lease.lease_id))
    };
    let text = manifest("job", 5, "");
    let submission = SubmitJob {
        signature: alice.key.sign(&manifest_payload(GUILD, &text)),
        manifest: text,
    };
    broker
        .submit_job(&alice.identity, &submission, &[], t0())
        .unwrap();
    let request = signed(t0());
    let lease = ask(&broker, &request, t0()).unwrap();
    assert!(lease.is_some());

    // The broker remembers the request after a restart, and if its clock goes back.
    broker.tick(t0() + Duration::seconds(119)).unwrap();
    drop(broker);
    let broker = Broker::with_dice(config(&dir, BrokerPolicy::default()), || Ok(0.999)).unwrap();
    let last = t0() + Duration::seconds(60);
    assert_eq!(ask(&broker, &request, last).unwrap(), lease);

    let kept = || -> u32 {
        let db = rusqlite::Connection::open(dir.path().join("guild.db")).unwrap();
        db.query_row("SELECT COUNT(*) FROM requests", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(kept(), 1);
    // It does not remember it for ever, but by then the request is too old.
    let too_late = last + Duration::milliseconds(1);
    for now in [too_late, t0() + Duration::seconds(121)] {
        broker.tick(now).unwrap();
        let late = ask(&broker, &request, now);
        assert!(
            matches!(uncertain(late), BrokerError::Unauthorized(_)),
            "{now}"
        );
    }
    assert_eq!(kept(), 0);
    let now = t0() + Duration::seconds(121);
    assert!(ask(&broker, &signed(now), now).unwrap().is_some());
}

// ---- Receipts ---------------------------------------------------------------

#[test]
fn a_request_that_fails_halfway_leaves_nothing_behind() {
    let f = guild(Audits::Never);
    let w1 = &f.workers[0];
    f.submit(&manifest("job", 1, ""));
    let expired = f.lease(w1, t0()).unwrap().expires_at;
    // The lease lapses in one table, and its shard cannot follow in another.
    let db = rusqlite::Connection::open(f.dir.path().join("guild.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER broken BEFORE UPDATE ON shards
         BEGIN SELECT RAISE(ABORT, 'broken'); END",
    )
    .unwrap();
    let failed = f.lease_for(w1, &signed(expired), expired);
    assert!(matches!(failed, Err(BrokerError::Database(_))));
    assert_eq!(f.active_leases(w1), 1);

    db.execute_batch("DROP TRIGGER broken").unwrap();
    let next = f.lease_for(w1, &signed(expired), expired).unwrap();
    assert!(next.is_some());
}

#[test]
fn receipts_must_match_the_lease_and_the_uploaded_output() {
    let f = guild(Audits::Never);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, ""));
    let lease = f.lease(w1, t0()).unwrap();
    let send = |node: &Node, receipt: &ShardReceipt| {
        f.broker
            .submit_receipt(&node.id(), &lease.lease_id, receipt, t0())
    };
    let good = f.receipt(w1, &lease, "out");

    assert!(matches!(send(w1, &good), Err(BrokerError::Conflict(_)))); // nothing uploaded
    f.broker
        .store_output(&w1.id(), &lease.lease_id, b"out", t0())
        .unwrap();
    let second = f
        .broker
        .store_output(&w1.id(), &lease.lease_id, b"other", t0());
    assert!(matches!(second, Err(BrokerError::Conflict(_))));

    let stolen = f.receipt(w2, &lease, "out");
    assert!(matches!(send(w2, &stolen), Err(BrokerError::NotFound(_))));
    let forged = good.clone().signed(&w2.key);
    assert!(matches!(
        send(w1, &forged),
        Err(BrokerError::Unauthorized(_))
    ));
    let other_runtime = ShardReceipt {
        runtime: MLX.to_string(),
        ..good.clone()
    }
    .signed(&w1.key);
    assert!(matches!(
        send(w1, &other_runtime),
        Err(BrokerError::Invalid(_))
    ));
    assert_eq!(f.balance(w1, t0()), 0.0);

    // Retrying after a lost response neither fails nor pays twice.
    send(w1, &good).unwrap();
    send(w1, &good).unwrap();
    assert!(close_to(f.balance(w1, t0()), 1.0));
}

// ---- Verifiers --------------------------------------------------------------

/// Which of these outputs the broker still has.
fn kept(guild: &Fixture, outputs: &[&str]) -> Vec<bool> {
    let dir = guild.dir.path().join("outputs");
    let is_there = |output: &&str| dir.join(sha256_hex(output.as_bytes())).exists();
    outputs.iter().map(is_there).collect()
}

/// Uploading takes nothing but bandwidth, so whoever never hands anything in could fill the
/// disk.
#[test]
fn an_output_goes_with_its_lease_unless_a_receipt_names_it() {
    let guild = guild(Audits::Never);
    let [w1, w2, w3, w4] = &guild.workers;
    guild.submit(&manifest("job", 5, ""));
    let upload = |node: &Node, output: &str| {
        let lease = guild.lease(node, t0()).unwrap();
        let id = &lease.lease_id;
        let stored = guild
            .broker
            .store_output(&node.id(), id, output.as_bytes(), t0());
        stored.unwrap();
        lease
    };
    let outputs = ["given back", "lapsed", "handed in", "common"];
    let given_back = upload(w1, outputs[0]);
    upload(w2, outputs[1]);
    guild.work(w3, outputs[2], t0());
    let common = upload(w3, outputs[3]);
    let same = upload(w4, outputs[3]);
    guild.give_up(w1, &given_back, t0());
    guild.give_up(w4, &same, t0());
    assert_eq!(kept(&guild, &outputs), [true; 4]);
    guild.broker.tick(t0()).unwrap();
    assert_eq!(kept(&guild, &outputs), [false, true, true, true]);

    // Whoever has a lease can upload the same output again.
    let again = upload(w1, outputs[0]);
    guild.broker.tick(t0()).unwrap();
    assert_eq!(kept(&guild, &outputs), [true; 4]);
    guild.finish(w1, &again, outputs[0], t0());
    guild.finish(w3, &common, outputs[3], t0());
    let later = t0() + Duration::minutes(6);
    guild.broker.tick(later).unwrap();
    assert_eq!(kept(&guild, &outputs), [true, false, true, true]);
}

#[test]
fn a_slow_upload_cannot_bring_back_a_discarded_output() {
    let guild = guild(Audits::Never);
    guild.submit(&manifest("job", 2, ""));
    let worker = &guild.workers[0];
    let store = || {
        let lease = guild.lease(worker, t0()).unwrap();
        guild
            .broker
            .store_output(&worker.id(), &lease.lease_id, b"slow", t0())
    };
    let db = rusqlite::Connection::open(guild.dir.path().join("guild.db")).unwrap();
    // Put the database in the state that release and cleanup leave behind
    // between reserving a name and finishing the file. No race in the test.
    db.execute_batch(
        "CREATE TRIGGER discarded AFTER UPDATE OF output_sha256 ON leases
         WHEN NEW.output_sha256 IS NOT NULL BEGIN
             UPDATE leases SET state = 'released', output_sha256 = NULL WHERE id = NEW.id;
         END",
    )
    .unwrap();
    let lost = store();
    let files = || {
        let dir = guild.dir.path().join("outputs");
        let pending = std::fs::read_dir(dir.join(".pending")).unwrap().count();
        pending
            + std::fs::read_dir(dir)
                .unwrap()
                .filter(|f| f.as_ref().unwrap().path().is_file())
                .count()
    };
    assert_eq!(
        files(),
        0,
        "neither the output nor a partial file may survive"
    );
    assert!(matches!(lost, Err(BrokerError::Conflict(_))));
    db.execute_batch("DROP TRIGGER discarded").unwrap();
    store().unwrap();
    assert_eq!(kept(&guild, &["slow"]), [true]);
    assert_eq!(files(), 1);
}

#[test]
fn a_crash_during_an_upload_leaves_no_file_after_the_lease_ends() {
    let guild = guild(Audits::Never);
    guild.submit(&manifest("job", 3, ""));
    let [one, two, three, _] = &guild.workers;
    let first = guild.lease(one, t0()).unwrap();
    let second = guild.lease(two, t0()).unwrap();
    let third = guild.lease(three, t0()).unwrap();
    let dir = guild.dir.path().join("outputs/.pending");
    let interrupted = [&first, &second, &third].map(|lease| {
        let path = dir.join(format!("{}.{}", lease.lease_id, "f".repeat(32)));
        std::fs::write(&path, b"partial").unwrap();
        path
    });
    let other = dir.join("unrelated");
    std::fs::write(&other, b"leave this alone").unwrap();
    let broker = Broker::open(config(&guild.dir, BrokerPolicy::default())).unwrap();
    broker.tick(t0()).unwrap();
    assert!(interrupted.iter().all(|p| p.exists()));
    guild.give_up(one, &first, t0());
    guild.finish(two, &second, "whole", t0());
    broker.tick(t0()).unwrap();
    assert!(!interrupted[0].exists());
    assert!(!interrupted[1].exists());
    assert!(interrupted[2].exists());
    broker.tick(t0() + Duration::minutes(6)).unwrap();
    assert!(!interrupted[2].exists());
    assert!(other.exists());
    assert_eq!(kept(&guild, &["whole"]), [true]);
}

#[test]
fn a_failed_deletion_does_not_delay_other_jobs() {
    let f = guild(Audits::Never);
    let (earlier, _) = f.closed_job();
    let late = f.status(&earlier).escrow.deadline.unwrap() + Duration::seconds(1);
    let next = f.submit(&manifest("next", 1, ""));
    f.work(&f.workers[1], "next", t0());
    f.submit(&manifest("unfinished", 1, ""));
    let worker = &f.workers[2];
    let lease = f.lease(worker, t0()).unwrap();
    let digest = f
        .broker
        .store_output(&worker.id(), &lease.lease_id, b"unused", t0())
        .unwrap();
    f.give_up(worker, &lease, t0());
    let other = &f.workers[3];
    let another = f.lease(other, t0()).unwrap();
    f.broker
        .store_output(&other.id(), &another.lease_id, b"also unused", t0())
        .unwrap();
    f.give_up(other, &another, t0());

    // A directory cannot be unlinked as a file, even when running as root.
    let path = f.dir.path().join("outputs").join(digest);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(matches!(f.broker.tick(late), Err(BrokerError::Storage(_))));
    assert_eq!(kept(&f, &["also unused"]), [false]);
    assert_eq!(f.status(&earlier).escrow.status, EscrowStatus::Forfeited);
    assert_eq!(f.status(&next).artifact_sha256, Some(sha256_hex(b"next")));
    // Once the disk is back in order, the next tick can remove the file.
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, b"unused").unwrap();
    f.broker.tick(late).unwrap();
    assert!(!path.exists());
}

/// The broker notes which output a lease has before the file is there.
#[test]
fn a_receipt_needs_the_file_and_not_only_its_name() {
    for job in [manifest("job", 1, ""), manifest("job", 1, SCORED)] {
        let guild = guild(Audits::Never);
        let [w1, ..] = &guild.workers;
        let job = guild.submit(&job);
        let lease = guild.lease(w1, t0()).unwrap();
        let output = scored(0, 4, "");
        let upload = || {
            let id = &lease.lease_id;
            let stored = guild
                .broker
                .store_output(&w1.id(), id, output.as_bytes(), t0());
            stored.unwrap()
        };
        // The disk was full, for example.
        std::fs::remove_file(guild.dir.path().join("outputs").join(upload())).unwrap();
        let receipt = guild.receipt(w1, &lease, &output);
        let submit = || {
            guild
                .broker
                .submit_receipt(&w1.id(), &lease.lease_id, &receipt, t0())
        };
        let refused = submit().unwrap_err();
        assert!(matches!(refused, BrokerError::Conflict(_)), "{refused}");
        upload();
        submit().unwrap();
        assert_eq!(guild.status(&job).shards.verified, 1);
    }
}

#[test]
fn a_label_that_the_text_does_not_earn_is_refused() {
    let f = guild(Audits::Never);
    let [w1, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 6, SCORED));
    let try_with = |node: &Node, output: &str, rate: f64| {
        let lease = f.lease(node, t0()).unwrap();
        let item = lease.shard_index;
        let output = output.replace(r#""item":0"#, &format!(r#""item":{item}"#));
        f.broker
            .store_output(&node.id(), &lease.lease_id, output.as_bytes(), t0())
            .unwrap();
        let mut receipt = f.receipt(node, &lease, &output);
        receipt.metrics = BTreeMap::from([(PASS_RATE.to_string(), rate)]);
        let receipt = receipt.signed(&node.key);
        let result = f
            .broker
            .submit_receipt(&node.id(), &lease.lease_id, &receipt, t0());
        if result.is_err() {
            f.broker
                .release_lease(&node.id(), &lease.lease_id, &signed(t0()), t0())
                .unwrap();
        }
        result.map_err(|err| err.to_string())
    };

    let honest = scored(0, 1, "");
    let flattering = honest.replace("false", "true");
    let shorter: String = honest.split_inclusive('\n').skip(1).collect();
    let unlabeled = honest.replace(r#","passed":false"#, "");
    for (node, output, rate, reason) in [
        (w1, flattering.as_str(), 1.0, "line 2 is not"),
        (w1, &shorter, 0.0, "3 completions instead of 4"),
        (w1, &unlabeled, 0.25, "line 2 is not"),
        (w2, "not even JSON", 0.25, "line 1 is not"),
        // Honest labels, but a claim that would sway the comparison.
        (w2, &honest, 1.0, "metrics do not match"),
    ] {
        let err = try_with(node, output, rate).unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    assert_eq!(f.balance(w1, t0()), 0.0);
    assert_eq!(f.balance(w2, t0()), 0.0);

    // The first shard has failed five times by now, so this is the next one.
    try_with(w3, &honest, 0.25).unwrap();
    assert!(close_to(f.balance(w3, t0()), 1.0));
    assert_eq!(f.status(&job).shards.verified, 1);
}

#[test]
fn extra_metrics_are_refused_with_a_verifier() {
    let f = guild(Audits::Never);
    let [w1, ..] = &f.workers;
    f.submit(&manifest("job", 1, SCORED));
    let lease = f.lease(w1, t0()).unwrap();
    let output = scored(0, 1, "");
    f.broker
        .store_output(&w1.id(), &lease.lease_id, output.as_bytes(), t0())
        .unwrap();
    let honest = f.receipt(w1, &lease, &output);
    for change in [
        |metrics: &mut BTreeMap<String, f64>| metrics.clear(),
        |metrics: &mut BTreeMap<String, f64>| {
            metrics.insert("speed".to_string(), 1.0);
        },
    ] {
        let mut receipt = honest.clone();
        change(&mut receipt.metrics);
        let receipt = receipt.signed(&w1.key);
        let refused = f
            .broker
            .submit_receipt(&w1.id(), &lease.lease_id, &receipt, t0());
        assert!(matches!(refused, Err(BrokerError::Invalid(_))));
    }
    f.broker
        .submit_receipt(&w1.id(), &lease.lease_id, &honest, t0())
        .unwrap();
}

#[test]
fn every_item_is_checked_against_its_own_answer() {
    let f = guild(Audits::Never);
    let [w1, ..] = &f.workers;
    let text = manifest("job", 2, SCORED);
    let request = SubmitJob {
        signature: f.alice.key.sign(&manifest_payload(GUILD, &text)),
        manifest: text,
    };
    let submit = |answers: &[f64]| {
        f.broker
            .submit_job(&f.alice.identity, &request, answers, t0())
    };
    for incomplete in [[].as_slice(), &[42.0], &[42.0, 7.0, 7.0]] {
        assert!(matches!(submit(incomplete), Err(BrokerError::Invalid(_))));
    }
    submit(&[42.0, 7.0]).unwrap();
    f.work(w1, &scored(0, 1, ""), t0());

    // The second item expects 7, so the other three rollouts are right.
    let swapped = scored(1, 1, "").replace("true", "?");
    let swapped = swapped.replace("false", "true").replace('?', "false");
    f.work(w1, &swapped, t0());
    assert!(close_to(f.balance(w1, t0()), 2.0));
}

// ---- Adjudication -----------------------------------------------------------

#[test]
fn an_audit_needs_a_stranger_and_pays_both() {
    let f = guild(Audits::Always);
    let [w1, w2, ..] = &f.workers;
    let job = f.submit(&manifest("job", 1, ""));
    f.work(w1, "same", t0());
    assert_eq!(f.balance(w1, t0()), 0.0, "payment waits for the audit");
    assert!(close_to(f.reserved(), 2.0), "but it stays reserved");

    assert!(f.lease(w1, t0()).is_none(), "no auditing one's own result");
    assert!(
        f.lease(&f.alice, t0()).is_none(),
        "no auditing one's own job"
    );
    f.work(w2, "same", t0());

    let status = f.status(&job);
    assert_eq!((status.shards.verified, status.shards.audited), (1, 1));
    assert!(close_to(f.balance(w1, t0()), 1.0));
    assert!(close_to(f.balance(w2, t0()), 1.0));
}

#[test]
fn a_tie_break_pays_the_majority_and_opens_a_case_against_the_loser() {
    let f = guild(Audits::Always);
    let [cheat, honest, judge, late] = &f.workers;
    let job = f.submit(&manifest("job", 1, ""));
    f.work(cheat, "forged", t0());
    f.work(honest, "genuine", t0());
    assert_eq!(f.status(&job).shards.open, 1);
    for party in [cheat, honest] {
        assert!(
            f.lease(party, t0()).is_none(),
            "neither side breaks the tie"
        );
    }
    f.work(judge, "genuine", t0());
    assert!(f.lease(late, t0()).is_none());

    f.broker.tick(t0()).unwrap();
    assert_eq!(f.status(&job).artifact_sha256, Some(sha256_hex(b"genuine")));
    assert_eq!(f.balance(cheat, t0()), 0.0);
    assert!(close_to(f.balance(honest, t0()), 1.0));
    assert!(close_to(f.balance(judge, t0()), 1.0));
    assert_eq!(f.open_cases(cheat), 1);
    let reserved = f.reserved();
    assert_eq!(reserved, 0.0);
}

#[test]
fn the_third_case_ends_the_work_until_an_operator_decides() {
    let f = guild(Audits::Always);
    let [cheat, honest, judge, _] = &f.workers;
    f.submit(&manifest("job", 4, ""));
    for _ in 0..3 {
        f.work(cheat, "forged", t0());
        f.work(honest, "genuine", t0());
        f.work(judge, "genuine", t0());
    }
    let refused = f.lease_for(cheat, &signed(t0()), t0());
    assert!(matches!(refused, Err(BrokerError::Conflict(_))));
    f.broker.reinstate_member(&cheat.id()).unwrap();
    assert!(f.lease(cheat, t0()).is_some());
}

/// A Guild whose dice pick the results in `audited`, counted from 1.
fn guild_that_audits(audited: &'static [u32]) -> Fixture {
    let mut f = guild(Audits::Never);
    let results = AtomicU32::new(0);
    let throw = move || {
        let result = results.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(if audited.contains(&result) {
            0.0
        } else {
            0.999
        })
    };
    f.broker = Broker::with_dice(config(&f.dir, BrokerPolicy::default()), throw).unwrap();
    f
}

/// Otherwise somebody could work a case off and cheat again, or earn trust with cheap
/// shards and spend it on expensive ones.
#[test]
fn honest_work_does_not_make_up_for_a_lost_verdict() {
    let f = guild_that_audits(&[101]);
    let [cheat, w2, w3, _] = &f.workers;
    let expensive = manifest("expensive", 1, "").replace("= 1.0", "= 5.0");
    f.submit(&manifest("cheap", 100, "").replace("ncu_per_shard = 1.0", "ncu_per_shard = 0.01"));
    for _ in 0..100 {
        f.work(cheat, "genuine", t0());
    }
    f.submit(&expensive);
    f.work(cheat, "forged", t0());
    f.work(w2, "genuine", t0());
    f.work(w3, "genuine", t0());
    assert_eq!(f.open_cases(cheat), 1);

    // The dice would let everything pass from now on.
    let job = f.submit(&manifest("later", 4, ""));
    for n in 1..=3 {
        f.work(cheat, "genuine", t0());
        assert_eq!(f.status(&job).shards.verified, n - 1);
        f.work(w2, "genuine", t0());
        let shards = f.status(&job).shards;
        assert_eq!((shards.verified, shards.audited), (n, n));
    }
    assert_eq!(f.open_cases(cheat), 1);
    // This does not concern anybody else...
    f.work(w2, "genuine", t0());
    let shards = f.status(&job).shards;
    assert_eq!((shards.verified, shards.audited), (4, 3));
    // ...and ends once an operator has looked at it.
    f.broker.reinstate_member(&cheat.id()).unwrap();
    let job = f.submit(&manifest("forgiven", 1, ""));
    f.work(cheat, "genuine", t0());
    let shards = f.status(&job).shards;
    assert_eq!((shards.verified, shards.audited), (1, 0));
}

/// Whoever has an open case could otherwise wait until the others are asleep.
#[test]
fn a_doubted_result_does_not_count_unless_somebody_looked_at_it() {
    for (extra, looked, doubted) in [
        (String::new(), false, false),
        (String::new(), false, true),
        (by_likelihood(), false, false),
        (by_likelihood(), false, true),
        (by_likelihood(), true, true),
    ] {
        let f = guild(Audits::Always);
        let [w1, w2, w3, _] = &f.workers;
        if doubted {
            f.lose_a_verdict(w1, [w2, w3]);
        }
        let before = f.open_cases(w1);
        assert_eq!(before, u32::from(doubted));

        let job = f.submit(&manifest("job", 1, &extra));
        f.work(w1, &scored(0, 2, ""), t0());
        if looked {
            f.score(w2, &FITTING, t0());
        }
        let window_end = t0() + Duration::hours(24);
        f.broker.tick(window_end - Duration::seconds(1)).unwrap();
        assert_eq!(f.status(&job).shards.open, 1);
        f.broker.tick(window_end).unwrap();

        let accepted = looked || !doubted;
        let shards = f.status(&job).shards;
        assert_eq!((shards.verified, shards.audited), (accepted.into(), 0));
        assert_eq!(f.balance(w1, window_end), f64::from(u8::from(accepted)));
        assert_eq!(f.open_cases(w1), before, "nobody contradicted it either");
        let again = f.lease(w3, window_end);
        assert_eq!(again.is_some(), !accepted, "somebody else starts over");
        assert!(again.is_none_or(|lease| lease.output_to_score.is_none()));
    }
}

/// They could hand it in as their own and be paid for it.
#[test]
fn whoever_read_a_dropped_text_does_not_write_the_next_one() {
    let f = guild_that_audits(&[1]);
    let [w1, reader, w3, w4] = &f.workers;
    f.lose_a_verdict(w1, [w3, w4]);
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(w1, &scored(0, 2, "honest "), t0());
    let read = f.lease(reader, t0()).unwrap();
    assert!(read.output_to_score.is_some());
    f.give_up(reader, &read, t0());
    let window_end = t0() + Duration::hours(24);
    f.broker.tick(window_end).unwrap();
    assert_eq!(f.status(&job).shards.open, 1);

    assert_eq!(f.lease(reader, window_end), None);
    // Its writer would only write a text for nothing again...
    assert_eq!(f.lease(w1, window_end), None);
    let lease = f.lease(w3, window_end).unwrap();
    assert_eq!(lease.output_to_score, None);
    f.give_up(w3, &lease, window_end);
    // ...unless an operator says that it would count.
    f.broker.reinstate_member(&w1.id()).unwrap();
    let lease = f.lease(w1, window_end).unwrap();
    f.finish(w1, &lease, &scored(0, 2, "honest "), window_end);
    assert_eq!(f.status(&job).shards.verified, 1);
}

/// Inventing a text takes no time, but it takes others a while to find out.
#[test]
fn what_follows_a_sampled_result_waits_for_its_verdict() {
    for honest in [true, false] {
        for extra in [String::new(), by_likelihood()] {
            let f = guild_that_audits(&[3]);
            let [w1, w2, w3, w4] = &f.workers;
            let text = manifest("job", 12, &extra).replace("= 1.0", "= 0.5");
            let job = f.submit(&text);
            let style = if honest { "" } else { "invented " };
            for n in 0..12 {
                f.work(w1, &scored(n, 2, style), t0());
            }
            // The first two were accepted before there was any doubt.
            let verified = || f.status(&job).shards.verified;
            assert_eq!(verified(), 2);
            assert!(close_to(f.balance(w1, t0()), 1.0));
            let with_audit = if extra.is_empty() { 1.0 } else { 1.5 };
            assert!(close_to(f.reserved(), 10.0 * with_audit));
            // Others can only look at the one that the dice chose.
            let audit = f.lease(w2, t0()).unwrap();
            assert_eq!(audit.shard_index, 2);
            assert_eq!(f.lease(w3, t0()), None);
            f.give_up(w2, &audit, t0());

            // They find out what they were handed.
            let look = |worker: &Node, n| match (extra.is_empty(), honest) {
                (true, _) => f.work(worker, &scored(n, 2, ""), t0()),
                (false, true) => f.score(worker, &FITTING, t0()),
                (false, false) => f.score(worker, &INVENTED, t0()),
            };
            look(w3, 2);
            if !(honest && extra.is_empty()) {
                look(w4, 2);
            }
            if honest {
                assert_eq!(verified(), 12);
                assert!(close_to(f.balance(w1, t0()), 6.0));
                assert_eq!(f.status(&job).shards.audited, 1);
                continue;
            }
            // From here on, somebody looks at everything, until it is enough.
            assert_eq!(f.open_cases(w1), 1);
            for n in [3, 4] {
                assert!(f.lease(w1, t0()).is_none_or(|lease| lease.shard_index == 2));
                look(w3, n);
                look(w4, n);
            }
            assert_eq!(f.open_cases(w1), 3);
            assert!(close_to(f.balance(w1, t0()), 1.0));
            let reserved = f.reserved();
            assert_eq!(reserved, 0.0);
            // The rest starts over without costing Alice an audit.
            for _ in 0..7 {
                let lease = f.lease(w2, t0()).unwrap();
                assert_eq!(lease.output_to_score, None);
                f.finish(w2, &lease, &scored(lease.shard_index, 2, ""), t0());
            }
        }
    }
}

#[test]
fn results_wait_for_earlier_ones_only() {
    let f = guild_that_audits(&[2, 5]);
    let [w1, w2, w3, _] = &f.workers;
    let at = |minute| t0() + Duration::minutes(minute);
    let submit = |name, now| f.submit_as(&f.alice, &manifest(name, 4, ""), now);
    let jobs = [submit("first", at(0)), submit("second", at(1))].map(|job| job.unwrap().job_id);
    let verified = || jobs.each_ref().map(|job| f.status(job).shards.verified);
    for minute in 1..=4 {
        f.work(w1, "x", at(minute));
    }
    assert_eq!(verified(), [1, 0]);
    // It does not matter which job a result is for...
    f.work(w1, "x", at(5));
    f.work(w1, "x", at(6));
    assert_eq!(verified(), [1, 0]);
    // ...but whose it is does.
    let another = f.submit(&manifest("another", 1, ""));
    let lease = f.lease_of(w2, &another, at(7));
    f.finish(w2, &lease, "x", at(7));
    assert_eq!(f.status(&another).shards.verified, 1);
    assert_eq!(verified(), [1, 0]);

    // The verdict on the second result says nothing about the fifth.
    let audit = f.lease(w3, at(8)).unwrap();
    assert_eq!((&audit.job_id, audit.shard_index), (&jobs[0], 1));
    f.finish(w3, &audit, "x", at(8));
    assert_eq!(verified(), [4, 0]);
    let audit = f.lease(w3, at(9)).unwrap();
    f.finish(w3, &audit, "x", at(9));
    assert_eq!(verified(), [4, 2]);
}

/// Otherwise the last results would seem to come from before the one in question.
#[test]
fn results_keep_their_order_if_the_clock_goes_back() {
    let f = guild_that_audits(&[1, 3]);
    let [w1, w2, w3, _] = &f.workers;
    let at = |minute| t0() + Duration::minutes(minute);
    let job = f.submit(&manifest("job", 2, ""));
    let leases = [0, 1].map(|_| f.lease(w1, at(2)).unwrap());
    for (lease, minute) in leases.iter().zip([6, 5]) {
        f.finish(w1, lease, "forged", at(minute));
    }
    // A verdict on something else that the worker had a part in.
    let other = f.submit(&manifest("other", 1, ""));
    let lease = f.lease_of(w2, &other, at(5));
    f.finish(w2, &lease, "genuine", at(5));
    let audit = f.lease_of(w1, &other, at(5));
    f.finish(w1, &audit, "genuine", at(5));
    assert_eq!(f.status(&other).shards.audited, 1);
    assert_eq!(f.status(&job).shards.verified, 0);

    f.work(w2, "genuine", at(6));
    f.work(w3, "genuine", at(6));
    assert_eq!(f.open_cases(w1), 1);
    assert_eq!(f.status(&job).shards.verified, 1);
}

/// A score is compared with that of somebody else in any case.
#[test]
fn results_do_not_wait_for_the_scores_of_their_worker() {
    let f = guild_that_audits(&[1]);
    let [w1, w2, ..] = &f.workers;
    let job = f.submit(&manifest("job", 2, &by_likelihood()));
    f.work(w1, &scored(0, 2, ""), t0());
    f.score(w2, &FITTING, t0());
    f.work(w2, &scored(1, 2, ""), t0());
    assert_eq!(f.status(&job).shards.verified, 1);
}

#[test]
fn results_that_wait_are_paid_even_if_nobody_ever_looks() {
    for cancelled in [false, true] {
        let f = guild_that_audits(&[1]);
        let [w1, w2, ..] = &f.workers;
        let earlier = f.submit(&manifest("earlier", 1, ""));
        f.work(w1, "x", t0());
        let job = f.submit(&manifest("job", 4, ""));
        f.work(w1, "x", t0());
        let running = f.lease(w1, t0()).unwrap();
        if cancelled {
            f.cancel(&job);
        }
        f.finish(w1, &running, "x", t0());
        let shards = f.status(&job).shards;
        let idle = if cancelled { 0 } else { 2 };
        assert_eq!((shards.verified, shards.open), (0, 2 + idle));
        assert_eq!(f.status(&job).closed_at, None);
        assert!(close_to(f.reserved(), 6.0));

        let window_end = t0() + Duration::hours(24);
        f.broker.tick(window_end - Duration::seconds(1)).unwrap();
        assert_eq!(f.status(&job).shards.verified, 0);
        f.broker.tick(window_end).unwrap();
        assert_eq!(f.status(&earlier).shards.verified, 1);
        let shards = f.status(&job).shards;
        assert_eq!((shards.verified, shards.open), (2, idle));
        assert!(close_to(f.balance(w1, window_end), 3.0));
        assert_eq!(f.status(&job).closed_at.is_some(), cancelled);
        assert_eq!(f.lease(w2, window_end).is_some(), !cancelled);
    }
}

/// In a Guild of three, only one member can look at a result. If the two disagree, nobody
/// can say who is wrong, but it is no reason to accept the rest.
#[test]
fn what_waited_for_a_contradicted_result_is_audited() {
    for extra in [String::new(), by_likelihood()] {
        let f = guild_that_audits(&[1]);
        let [w1, w2, w3, _] = &f.workers;
        let job = f.submit(&manifest("job", 4, &extra));
        for n in 0..4 {
            f.work(w1, &scored(n, 2, "invented "), t0());
        }
        let look = |worker: &Node, n, now| {
            if extra.is_empty() {
                f.work(worker, &scored(n, 2, ""), now);
            } else {
                f.score(worker, &INVENTED, now);
            }
        };
        look(w2, 0, t0());
        let window_end = t0() + Duration::hours(24);
        f.broker.tick(window_end).unwrap();
        let shards = f.status(&job).shards;
        assert_eq!((shards.failed, shards.verified, shards.open), (1, 0, 3));
        assert_eq!(f.open_cases(w1), 0);
        assert_eq!(f.balance(w1, window_end), 0.0);

        look(w2, 1, window_end);
        look(w3, 1, window_end);
        assert_eq!(f.open_cases(w1), 1);
    }
}

/// Otherwise a requester could read the texts of somebody with a case, cancel the job, and
/// not pay for them.
#[test]
fn a_cancelled_job_waits_for_a_look_at_doubted_results() {
    for looked in [true, false] {
        let f = guild_that_audits(&[1]);
        let [w1, w2, w3, _] = &f.workers;
        let earlier = f.submit(&manifest("earlier", 1, ""));
        f.work(w1, "forged", t0());
        let job = f.submit(&manifest("job", 4, ""));
        f.work(w1, "genuine", t0());
        let running = f.lease(w1, t0()).unwrap();
        // The first result only becomes doubtful after the end of the job.
        f.cancel(&job);
        f.work(w2, "genuine", t0());
        f.work(w3, "genuine", t0());
        assert_eq!(f.status(&earlier).shards.audited, 1);
        f.finish(w1, &running, "genuine", t0());
        let shards = f.status(&job).shards;
        assert_eq!((shards.open, shards.failed), (2, 2));

        // Those that are under way when the job ends are no exception.
        let another = f.submit(&manifest("another", 1, ""));
        let lease = f.lease_of(w1, &another, t0());
        f.finish(w1, &lease, "genuine", t0());
        f.cancel(&another);
        assert_eq!(f.status(&another).shards.open, 1);

        if looked {
            for _ in 0..3 {
                f.work(w2, "genuine", t0());
            }
        }
        assert_eq!(f.lease(w3, t0()).is_none(), looked);
        let window_end = t0() + Duration::hours(24);
        f.broker.tick(window_end).unwrap();
        let verified = if looked { 2 } else { 0 };
        let status = f.status(&job);
        assert_eq!(
            (status.shards.verified, status.shards.failed),
            (verified, 4 - verified)
        );
        assert!(status.closed_at.is_some());
        assert!(f.status(&another).closed_at.is_some());
        let paid = if looked { 3.0 } else { 0.0 };
        assert!((f.balance(w1, t0()) - paid).abs() < 0.1);
        assert!(f.lease(w3, window_end).is_none(), "nobody starts over");
    }
}

/// Several windows can end at once, also for a worker who has been stopped.
#[test]
fn stopping_a_worker_leaves_audits_that_are_under_way_alone() {
    let f = guild(Audits::Always);
    let [cheat, w2, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 8, ""));
    for _ in 0..8 {
        f.work(cheat, "forged", t0());
    }
    // Two audits are still running when the third verdict falls.
    for _ in 0..2 {
        f.lease(w4, t0()).unwrap();
    }
    for _ in 0..3 {
        f.work(w2, "genuine", t0());
        f.work(w3, "genuine", t0());
    }
    assert_eq!(f.open_cases(cheat), 3);
    assert_eq!(f.status(&job).shards.verified, 3);
    assert!(close_to(f.reserved(), 4.0), "for the two that are running");
    let fresh = f.lease(w2, t0()).unwrap();
    f.give_up(w2, &fresh, t0());

    // Neither of them finishes. Nobody looks at these texts any more.
    let window_end = t0() + Duration::hours(24);
    f.broker.tick(window_end).unwrap();
    assert_eq!(f.balance(cheat, window_end), 0.0);
    let reserved = f.reserved();
    assert_eq!(reserved, 0.0);
    for _ in 0..5 {
        f.work(w2, "genuine", window_end);
    }
}

#[test]
fn an_operator_sees_what_to_look_at() {
    let f = guild_that_audits(&[3]);
    let [cheat, w2, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 3, &by_likelihood()));
    for n in 0..3 {
        f.work(cheat, &scored(n, 2, "invented "), t0());
    }
    f.score(w2, &INVENTED, t0());
    f.score(w3, &FITTING, t0());
    f.score(w4, &INVENTED, t0());

    let verdict = |worker: &Node, scored_it| LostVerdict {
        job_id: job.clone(),
        shard_index: 2,
        worker_id: worker.id(),
        handed_in_at: t0(),
        scored: scored_it,
        is_undecided: false,
        output_sha256: sha256_hex(scored(2, 2, "invented ").as_bytes()),
    };
    let files = f
        .workers
        .each_ref()
        .map(|node| f.broker.case_file(&node.id()).unwrap());
    let expected = [
        (1, vec![verdict(cheat, false)], vec![(job.clone(), 2)]),
        (0, vec![], vec![]),
        (1, vec![verdict(w3, true)], vec![]),
        (0, vec![], vec![]),
    ];
    let expected = expected.map(|(open_cases, lost, unaudited)| CaseFile {
        open_cases,
        workers: vec![],
        lost,
        unaudited,
    });
    assert_eq!(files, expected);
    // Closing a case does not forget it.
    f.broker.reinstate_member(&cheat.id()).unwrap();
    let file = f.broker.case_file(&cheat.id()).unwrap();
    assert_eq!((file.open_cases, file.lost.len()), (0, 1));
}

#[test]
fn three_different_results_pay_and_blame_nobody() {
    let f = guild(Audits::Always);
    let job = f.submit(&manifest("job", 1, ""));
    for (node, output) in f.workers.iter().zip(["a", "b", "c"]) {
        f.work(node, output, t0());
    }
    assert_eq!(f.status(&job).shards.failed, 1);
    for node in &f.workers {
        assert_eq!(f.balance(node, t0()), 0.0);
        assert_eq!(f.open_cases(node), 0);
    }
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Released);
}

#[test]
fn a_member_whose_score_did_not_count_may_score_the_next_text_without_a_case() {
    for reinstated in [true, false] {
        let f = guild(Audits::Always);
        let [w1, w2, w3, w4] = &f.workers;
        f.lose_a_verdict(w1, [w3, w4]);
        f.lose_a_verdict(w2, [w3, w4]);
        f.submit(&manifest("job", 1, &by_likelihood()));
        f.work(w1, &scored(0, 2, ""), t0());
        f.score(w2, &FITTING, t0());
        let later = t0() + Duration::hours(24);
        f.broker.tick(later).unwrap();
        assert_eq!(f.balance(w2, t0()), 0.0);
        if reinstated {
            f.broker.reinstate_member(&w2.id()).unwrap();
        }
        assert!(f.lease(w2, later).is_none(), "they have read a text");
        f.work(w3, &scored(0, 2, ""), later);
        assert_eq!(f.lease(w2, later).is_some(), reinstated);
    }
}

#[test]
fn only_a_rerun_needs_the_same_runtime() {
    for (extra, expected) in [
        (SCORED.to_string(), None),
        (by_likelihood(), Some(MLX.to_string())),
    ] {
        let f = guild(Audits::Always);
        let [w1, w2, ..] = &f.workers;
        f.submit(&manifest("job", 1, &extra));
        f.work(w1, &scored(0, 2, ""), t0());
        let audit = f
            .broker
            .request_lease(&w2.id(), &signed(t0()), &offer(&[MLX]), t0());
        assert_eq!(audit.unwrap().map(|lease| lease.runtime), expected);
    }
}

#[test]
fn a_lost_rerun_of_a_huge_shard_costs_the_broker_nothing() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    let huge = "[workload.params]\nrollouts_per_prompt = 1";
    f.submit(
        &manifest("job", 200_000_000, huge).replace("shard_size = 1", "shard_size = 200000000"),
    );
    f.work(w1, "forged", t0());
    f.work(w2, "genuine", t0());
    // A list of its completions would take a second, and 800 MB.
    let start = std::time::Instant::now();
    f.work(w3, "genuine", t0());
    assert!(start.elapsed().as_millis() < 500, "{:?}", start.elapsed());
    assert_eq!(f.open_cases(w1), 1);
}

#[test]
fn a_rerun_does_not_say_that_it_is_an_audit() {
    let f = guild(Audits::Always);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, SCORED));
    let first = f.lease(w1, t0()).unwrap();
    f.finish(w1, &first, &scored(0, 2, ""), t0());
    let audit = f.lease(w2, t0()).unwrap();
    let disguised = Lease {
        lease_id: first.lease_id.clone(),
        ..audit
    };
    assert_eq!(disguised, first);
}

#[test]
fn waiting_for_opinions_ends_with_the_window() {
    let window_end = t0() + Duration::hours(24);

    // Nobody audits: the primary is accepted as unaudited.
    let f = guild(Audits::Always);
    let job = f.submit(&manifest("job", 1, ""));
    f.work(&f.workers[0], "x", t0());
    f.broker.tick(window_end - Duration::seconds(1)).unwrap();
    assert_eq!(f.status(&job).shards.open, 1);
    f.broker.tick(window_end).unwrap();
    let shards = f.status(&job).shards;
    assert_eq!((shards.verified, shards.audited), (1, 0));
    assert!(close_to(f.balance(&f.workers[0], window_end), 1.0));

    // Nobody breaks the tie: the shard fails and neither side is blamed.
    let f = guild(Audits::Always);
    let job = f.submit(&manifest("job", 1, ""));
    f.work(&f.workers[0], "x", t0());
    f.work(&f.workers[1], "y", t0());
    f.broker.tick(window_end).unwrap();
    assert_eq!(f.status(&job).shards.failed, 1);
    assert_eq!(f.open_cases(&f.workers[0]), 0);
    assert_eq!(f.balance(&f.workers[0], window_end), 0.0);
}

// ---- Audits by likelihood (RFC-0006) ----------------------------------------

#[test]
fn two_scores_that_agree_verify_a_text() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    let text = scored(0, 2, "");
    f.work(w1, &text, t0());

    let lease = f.lease(w2, t0()).unwrap();
    assert_eq!(lease.output_to_score, Some(sha256_hex(text.as_bytes())));
    assert_eq!(lease.completions_to_score, [0, 1, 2, 3]);
    assert_eq!(lease.quoted_ncu, 1.0);
    let receipt = f.scoring_receipt(w2, &lease, &FITTING);
    f.broker
        .submit_receipt(&w2.id(), &lease.lease_id, &receipt, t0())
        .unwrap();
    assert_eq!(f.status(&job).shards.open, 1, "one score is no proof");
    assert!(close_to(f.reserved(), 3.0));

    // Other hardware computes slightly different numbers.
    f.score(w3, &FITTING.map(|score| score + 0.03), t0());
    let shards = f.status(&job).shards;
    assert_eq!((shards.verified, shards.audited), (1, 1));
    for (node, earned) in [(w1, 1.0), (w2, 1.0), (w3, 1.0)] {
        assert!(close_to(f.balance(node, t0()), earned));
    }
    assert_eq!(f.reserved(), 0.0);
    f.broker.tick(t0()).unwrap();
    let artifact = f.status(&job).artifact_sha256;
    assert_eq!(artifact, Some(sha256_hex(text.as_bytes())));
}

#[test]
fn an_invented_text_costs_its_writer_and_somebody_else_starts_over() {
    let f = guild(Audits::Always);
    let [cheat, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    // The pass rate is plausible, but the model would never write this.
    f.work(cheat, &scored(0, 2, "invented "), t0());
    f.score(w2, &INVENTED, t0());
    f.score(w3, &INVENTED, t0());

    assert_eq!(f.balance(cheat, t0()), 0.0);
    assert_eq!(f.open_cases(cheat), 1);
    for scorer in [w2, w3] {
        assert!(close_to(f.balance(scorer, t0()), 1.0));
    }
    assert_eq!(f.status(&job).shards.open, 1);
    assert!(f.lease(cheat, t0()).is_none(), "no second try");

    // Whoever scored may write, and score the next text.
    let honest = scored(0, 1, "honest ");
    f.work(w2, &honest, t0());
    assert!(
        f.lease(cheat, t0()).is_none(),
        "nor a chance to take revenge"
    );
    f.score(w3, &FITTING, t0());
    f.score(w2, &FITTING, t0());
    f.broker.tick(t0()).unwrap();
    let status = f.status(&job);
    assert_eq!((status.shards.verified, status.shards.audited), (1, 1));
    assert_eq!(status.artifact_sha256, Some(sha256_hex(honest.as_bytes())));
}

#[test]
fn a_shard_with_invented_texts_only_is_abandoned() {
    let policy = BrokerPolicy {
        max_failed_attempts: 2,
        ..BrokerPolicy::default()
    };
    let f = guild_with(Audits::Always, policy);
    let [cheat, accomplice, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    for writer in [cheat, accomplice] {
        assert_eq!(f.status(&job).shards.open, 1);
        f.work(writer, &scored(0, 4, "invented "), t0());
        f.score(w3, &INVENTED, t0());
        f.score(w4, &INVENTED, t0());
    }
    let status = f.status(&job);
    assert_eq!(status.shards.failed, 1);
    assert_eq!(status.escrow.status, EscrowStatus::Released);
}

#[test]
fn a_scorer_who_does_not_run_the_model_is_caught() {
    let f = guild(Audits::Always);
    let [w1, lazy, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(w1, &scored(0, 2, ""), t0());
    f.score(lazy, &[-3.0; 4], t0()); // Would fit.
    f.score(w3, &FITTING, t0());
    assert_eq!(f.status(&job).shards.open, 1);
    f.score(w4, &FITTING, t0());

    let shards = f.status(&job).shards;
    assert_eq!((shards.verified, shards.audited), (1, 1));
    assert_eq!(f.balance(lazy, t0()), 0.0);
    assert_eq!(f.open_cases(lazy), 1);
    assert!(close_to(f.balance(w1, t0()), 1.0));
    assert!(close_to(f.balance(w3, t0()), 1.0));
    assert!(close_to(f.balance(w4, t0()), 1.0));
}

#[test]
fn an_output_that_nobody_could_score_is_refused() {
    let output = scored(0, 2, "").replace(r#","passed":true"#, "");
    let output = output.replace(r#","passed":false"#, "");
    let unlabeled = "[workload.params]\nrollouts_per_prompt = 4";
    for (audit, accepted) in [("rerun", true), ("likelihood", false)] {
        let f = guild(Audits::Always);
        let [w1, ..] = &f.workers;
        let extra = format!("audit = \"{audit}\"\n{unlabeled}");
        let submit = |output: &str| {
            f.submit(&manifest(&format!("job-{}", output.len()), 1, &extra));
            let lease = f.lease(w1, t0()).unwrap();
            f.broker
                .store_output(&w1.id(), &lease.lease_id, output.as_bytes(), t0())
                .unwrap();
            let receipt = f.receipt(w1, &lease, output);
            f.broker
                .submit_receipt(&w1.id(), &lease.lease_id, &receipt, t0())
        };
        submit(&output).unwrap();
        let shorter: String = output.split_inclusive('\n').skip(1).collect();
        for unusable in ["not even JSON", &shorter] {
            // Repeating the work shows that it is wrong. Nobody could score it.
            let result = submit(unusable);
            assert_eq!(result.is_ok(), accepted, "{audit}: {result:?}");
        }
    }
}

#[test]
fn a_writer_may_only_give_the_second_score() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(w1, &scored(0, 2, ""), t0());
    assert!(f.lease(w1, t0()).is_none(), "nobody else has scored");
    assert!(f.lease(&f.alice, t0()).is_none(), "it is Alice's job");
    f.score(w2, &FITTING, t0());
    assert!(f.lease(w2, t0()).is_none(), "one score per person");
    assert!(f.lease(&f.alice, t0()).is_none());
    f.score(w1, &FITTING, t0());
    assert_eq!(f.status(&job).shards.audited, 1);
    assert!(close_to(f.balance(w1, t0()), 2.0));

    // A writer who covers up for an invented text faces a stranger.
    let f = guild(Audits::Always);
    let [cheat, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(cheat, &scored(0, 2, "invented "), t0());
    f.score(w2, &INVENTED, t0());
    f.score(cheat, &FITTING, t0());
    assert!(f.lease(cheat, t0()).is_none());
    assert!(f.lease(w2, t0()).is_none());
    f.score(w3, &INVENTED, t0());
    assert_eq!(f.balance(cheat, t0()), 0.0);
    assert_eq!(f.open_cases(cheat), 1, "this is one matter");

    // Nor may the writer be the one who breaks a tie.
    let f = guild(Audits::Always);
    f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(cheat, &scored(0, 2, "invented "), t0());
    f.score(w2, &INVENTED, t0());
    f.score(w3, &FITTING, t0());
    assert!(f.lease(cheat, t0()).is_none());
}

#[test]
fn whoever_gives_up_a_score_is_not_asked_again() {
    let f = guild(Audits::Always);
    let [cheat, w2, w3, w4] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(cheat, &scored(0, 2, "invented "), t0());
    f.score(w2, &INVENTED, t0());

    // Holding on to the second score would end the window without a verdict.
    f.lease(cheat, t0()).unwrap();
    assert!(f.lease(w3, t0()).is_none());
    let later = t0() + Duration::seconds(300);
    assert!(f.lease(cheat, later).is_none());
    let released = f.lease(w3, later).unwrap();
    f.broker
        .release_lease(&w3.id(), &released.lease_id, &signed(later), later)
        .unwrap();
    assert!(f.lease(w3, later).is_none());
    f.score(w4, &INVENTED, later);

    assert_eq!(f.open_cases(cheat), 1);
    assert_eq!(f.status(&job).shards.open, 1);
    // This only concerned the scores of that text.
    assert!(f.lease(cheat, later).is_none());
    let rewrite = f.lease(w3, later).unwrap();
    assert_eq!(rewrite.output_to_score, None);
    assert_eq!(rewrite.quoted_ncu, 1.0);
}

/// A model may write on a machine that lacks the memory to score, and a job
/// needs every scorer it can get.
#[test]
fn writing_and_scoring_are_given_up_separately() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 8, &by_likelihood()));
    for item in 0..3 {
        f.work(w2, &scored(item, 2, ""), t0());
    }
    for _ in 0..3 {
        let lease = f.lease(w1, t0()).unwrap();
        assert!(lease.output_to_score.is_some());
        f.give_up(w1, &lease, t0());
    }
    let lease = f.lease(w1, t0()).unwrap();
    assert_eq!((lease.shard_index, lease.output_to_score), (3, None));
    assert_eq!(f.status(&job).given_up, 0);

    for _ in 0..3 {
        f.score(w3, &FITTING, t0());
        f.score(w2, &FITTING, t0());
    }
    for _ in 0..3 {
        let lease = f.lease(w3, t0()).unwrap();
        assert!(lease.output_to_score.is_none());
        f.give_up(w3, &lease, t0());
    }
    assert!(f.lease(w3, t0()).is_none());
    f.work(w2, &scored(7, 2, ""), t0());
    assert!(f.lease(w3, t0()).unwrap().output_to_score.is_some());
}

/// Even a shard that they gave up themselves.
#[test]
fn whoever_cannot_write_a_text_may_still_score_it() {
    let f = guild(Audits::Always);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, &by_likelihood()));
    for _ in 0..2 {
        let lease = f.lease(w1, t0()).unwrap();
        f.give_up(w1, &lease, t0());
    }
    assert!(f.lease(w1, t0()).is_none());
    f.work(w2, &scored(0, 2, ""), t0());
    f.score(w1, &FITTING, t0());
}

#[test]
fn a_lonely_score_can_accept_a_text_but_not_blame_its_writer() {
    for (scores, verified, earned) in [(FITTING, 1, [1.0, 1.0]), (INVENTED, 0, [0.0, 0.0])] {
        let f = guild(Audits::Always);
        let [w1, w2, ..] = &f.workers;
        let job = f.submit(&manifest("job", 1, &by_likelihood()));
        f.work(w1, &scored(0, 2, ""), t0());
        f.score(w2, &scores, t0() + Duration::hours(20));

        // The second score has a window of its own.
        let window_end = t0() + Duration::hours(44);
        f.broker.tick(window_end - Duration::seconds(1)).unwrap();
        assert_eq!(f.status(&job).shards.open, 1);
        f.broker.tick(window_end).unwrap();
        let shards = f.status(&job).shards;
        assert_eq!((shards.verified, shards.audited), (verified, 0));
        assert_eq!(shards.failed, 1 - verified);
        for (node, earned) in [w1, w2].into_iter().zip(earned) {
            assert!(close_to(f.balance(node, window_end), earned));
            assert_eq!(f.open_cases(node), 0);
        }
    }
}

/// They have been wrong before, and nobody looks at this score.
#[test]
fn a_lonely_score_from_somebody_with_a_case_does_not_count() {
    for scores in [FITTING, INVENTED] {
        for writer_doubted in [false, true] {
            let f = guild(Audits::Always);
            let [w1, lazy, w3, w4] = &f.workers;
            f.lose_a_verdict(lazy, [w3, w4]);
            if writer_doubted {
                f.lose_a_verdict(w1, [w3, w4]);
            }
            let job = f.submit(&manifest("job", 1, &by_likelihood()));
            f.work(w1, &scored(0, 2, ""), t0());
            f.score(lazy, &scores, t0());
            let window_end = t0() + Duration::hours(24);
            f.broker.tick(window_end).unwrap();

            // The same as if nobody had looked.
            let accepted = u32::from(!writer_doubted);
            let shards = f.status(&job).shards;
            assert_eq!((shards.verified, shards.failed), (accepted, 0));
            assert!(close_to(f.balance(w1, window_end), accepted.into()));
            assert_eq!(f.balance(lazy, window_end), 0.0);
            // The score is no longer among those that wait for a verdict.
            assert_eq!(f.leases_of(lazy, "submitted"), 0);
            assert_eq!(f.leases_of(lazy, "unpaid"), 1);
        }
    }
}

#[test]
fn a_cancelled_job_does_not_wait_for_more_scores() {
    for (scores, verified) in [(FITTING, 1), (INVENTED, 0)] {
        let f = guild(Audits::Always);
        let [w1, w2, w3, _] = &f.workers;
        let job = f.submit(&manifest("job", 1, &by_likelihood()));
        f.work(w1, &scored(0, 2, ""), t0());
        let running = f.lease(w2, t0()).unwrap();
        f.cancel(&job);
        assert_eq!(f.status(&job).shards.open, 1);

        let receipt = f.scoring_receipt(w2, &running, &scores);
        f.broker
            .submit_receipt(&w2.id(), &running.lease_id, &receipt, t0())
            .unwrap();
        assert!(f.lease(w3, t0()).is_none());
        f.broker.tick(t0()).unwrap();
        let status = f.status(&job);
        assert_eq!(status.shards.verified, verified);
        assert!(status.closed_at.is_some());
    }

    // The second score may still refute the text, but nobody starts over.
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    let job = f.submit(&manifest("job", 1, &by_likelihood()));
    f.work(w1, &scored(0, 2, ""), t0());
    f.score(w2, &INVENTED, t0());
    let running = f.lease(w3, t0()).unwrap();
    f.cancel(&job);
    let receipt = f.scoring_receipt(w3, &running, &INVENTED);
    f.broker
        .submit_receipt(&w3.id(), &running.lease_id, &receipt, t0())
        .unwrap();
    let status = f.status(&job);
    assert_eq!(status.shards.failed, 1);
    assert_eq!(status.escrow.status, EscrowStatus::Released);
    assert_eq!(f.open_cases(w1), 1);
}

/// Whoever hands in inventions could otherwise use up the credit that it takes to look
/// at them.
#[test]
fn an_audit_does_not_wait_for_credit() {
    let policy = BrokerPolicy {
        overdraft_limit_ncu: -3.0,
        ..BrokerPolicy::default()
    };
    // Two scores of a shard with 1,024 completions cost 0.375 each.
    for (audit, reserved) in [("rerun", 2.0), ("likelihood", 1.75)] {
        let f = guild_with(Audits::Always, policy.clone());
        let [w1, w2, w3, _] = &f.workers;
        let extra = format!("audit = \"{audit}\"\n[workload.params]\nrollouts_per_prompt = 256");
        let job = manifest("job", 8, &extra).replace("shard_size = 1", "shard_size = 4");
        f.submit(&job);
        f.work(w1, &large_text(""), t0());
        assert!(close_to(f.reserved(), reserved));
        assert!(f.lease(w1, t0()).is_none(), "no credit for another shard");
        let audit = f.lease(w2, t0()).unwrap();
        assert_eq!(audit.shard_index, 0);
        assert!(close_to(f.reserved(), reserved), "this one is paid for");
        assert!(f.lease(w3, t0()).is_none());
    }
}

/// Four items with many rollouts each, and dice that say how often they were thrown.
fn large_shard(rollouts: u32) -> (Fixture, Arc<AtomicU32>, String) {
    let mut f = guild(Audits::Always);
    let thrown = Arc::new(AtomicU32::new(0));
    let count = thrown.clone();
    let throw = move || {
        let n = count.fetch_add(1, Ordering::Relaxed);
        Ok(f64::from(n.wrapping_mul(2_654_435_769)) / 2_f64.powi(32))
    };
    f.broker = Broker::with_dice(config(&f.dir, BrokerPolicy::default()), throw).unwrap();
    let extra = format!(
        "audit = \"likelihood\"\n[workload.params]\nrollouts_per_prompt = {rollouts}\n\
         max_tokens = 32768"
    );
    let job = manifest("job", 4, &extra)
        .replace("shard_size = 1", "shard_size = 4")
        .replace("spot_check_rate = 0.5", "spot_check_rate = 1.0");
    let job = f.submit(&job);
    (f, thrown, job)
}

fn large_text(style: &str) -> String {
    let line = |item, rollout| {
        format!(
            r#"{{"item":{item},"rollout":{rollout},"text":"{style}{item} {rollout}","finish_reason":"stop"}}{}"#,
            '\n'
        )
    };
    (0..4)
        .flat_map(|item| (0..256).map(move |rollout| line(item, rollout)))
        .collect()
}

/// Otherwise a writer could do the work only where others will look.
#[test]
fn nobody_knows_what_an_audit_scores_before_the_text_is_fixed() {
    let (f, thrown, job) = large_shard(256);
    let [w1, w2, w3, w4] = &f.workers;
    let writing = f.lease(w1, t0()).unwrap();
    assert!(writing.completions_to_score.is_empty());
    assert_eq!(thrown.load(Ordering::Relaxed), 0);
    f.finish(w1, &writing, &large_text(""), t0());
    assert!(thrown.load(Ordering::Relaxed) > 128);

    // Everybody who scores this text looks at the same part of it.
    let first = f.lease(w2, t0()).unwrap();
    let places = first.completions_to_score.clone();
    assert_eq!(places.len(), 128);
    assert!(places.is_sorted_by(|a, b| a < b));
    assert!(places[127] < 1_024);
    assert!(close_to(first.quoted_ncu, 0.375));
    // Not all of the text, which would be more than was asked and paid for.
    let everything = f.scoring_receipt(w2, &first, &[-1.0; 1_024]);
    let refused = f
        .broker
        .submit_receipt(&w2.id(), &first.lease_id, &everything, t0());
    assert!(refused.unwrap_err().to_string().contains("instead of 128"));
    let receipt = f.scoring_receipt(w2, &first, &[-1.0; 128]);
    f.broker
        .submit_receipt(&w2.id(), &first.lease_id, &receipt, t0())
        .unwrap();

    let second = f.lease(w3, t0()).unwrap();
    assert_eq!(second.completions_to_score, places);
    let receipt = f.scoring_receipt(w3, &second, &[-0.5; 128]);
    f.broker
        .submit_receipt(&w3.id(), &second.lease_id, &receipt, t0())
        .unwrap();
    let third = f.lease(w4, t0()).expect("a tie to break");
    assert_eq!(third.completions_to_score, places);
    let receipt = f.scoring_receipt(w4, &third, &[-1.0; 128]);
    f.broker
        .submit_receipt(&w4.id(), &third.lease_id, &receipt, t0())
        .unwrap();
    assert_eq!(f.status(&job).shards.audited, 1);
    assert!(close_to(f.balance(w4, t0()), 0.375));
}

/// Whoever scored the first text knows where an audit looked at it.
#[test]
fn the_next_text_of_a_shard_is_scored_elsewhere() {
    let (f, _, job) = large_shard(256);
    let [cheat, w2, w3, w4] = &f.workers;
    f.work(cheat, &large_text("invented "), t0());
    let places = f.lease(w2, t0()).unwrap();
    let receipt = f.scoring_receipt(w2, &places, &[10.0; 128]);
    f.broker
        .submit_receipt(&w2.id(), &places.lease_id, &receipt, t0())
        .unwrap();
    f.score(w3, &[10.0; 128], t0());
    assert_eq!(f.status(&job).shards.open, 1, "somebody else starts over");

    f.work(w2, &large_text(""), t0());
    let again = f.lease(w4, t0()).unwrap();
    assert_eq!(again.completions_to_score.len(), 128);
    assert_ne!(again.completions_to_score, places.completions_to_score);
}

/// The limit of the job says little about them.
#[test]
fn an_audit_scores_fewer_texts_if_they_are_long() {
    let (f, _, _) = large_shard(32);
    let [w1, w2, ..] = &f.workers;
    let long = "1".repeat(32_768);
    let text: String = (0..128)
        .map(|n| {
            format!(
                r#"{{"item":{},"rollout":{},"text":"{long}","finish_reason":"length"}}{}"#,
                n / 32,
                n % 32,
                '\n'
            )
        })
        .collect();
    f.work(w1, &text, t0());
    let lease = f.lease(w2, t0()).unwrap();
    assert_eq!(lease.completions_to_score.len(), 32);
    assert!(close_to(lease.quoted_ncu, 0.75));
}

/// Audits that began before there were samples end as they began.
#[test]
fn an_audit_without_a_sample_scores_everything() {
    let (f, _, job) = large_shard(256);
    let [w1, w2, w3, _] = &f.workers;
    f.work(w1, &large_text(""), t0());
    let db = rusqlite::Connection::open(f.dir.path().join("guild.db")).unwrap();
    db.execute("UPDATE shards SET to_score = NULL", []).unwrap();
    for node in [w2, w3] {
        let lease = f.lease(node, t0()).unwrap();
        assert!(lease.completions_to_score.iter().copied().eq(0..1_024));
        assert!(close_to(lease.quoted_ncu, 1.0));
        let receipt = f.scoring_receipt(node, &lease, &[-1.0; 1_024]);
        f.broker
            .submit_receipt(&node.id(), &lease.lease_id, &receipt, t0())
            .unwrap();
    }
    assert_eq!(f.status(&job).shards.audited, 1);
}

#[test]
fn a_receipt_has_one_score_per_rollout_of_a_text_to_score() {
    let f = guild(Audits::Always);
    let [w1, w2, ..] = &f.workers;
    f.submit(&manifest("job", 1, &by_likelihood()));
    let send = |node: &Node, lease: &Lease, receipt: ShardReceipt| {
        let receipt = receipt.signed(&node.key);
        f.broker
            .submit_receipt(&node.id(), &lease.lease_id, &receipt, t0())
            .map_err(|err| err.to_string())
    };

    // A writer who sends scores along must not pass for a scorer.
    let text = scored(0, 2, "");
    let writing = f.lease(w1, t0()).unwrap();
    f.broker
        .store_output(&w1.id(), &writing.lease_id, text.as_bytes(), t0())
        .unwrap();
    let honest = f.receipt(w1, &writing, &text);
    let mut decorated = honest.clone();
    decorated.scores = numbers(&FITTING);
    let err = send(w1, &writing, decorated).unwrap_err();
    assert!(err.contains("4 scores instead of 0"), "{err}");
    send(w1, &writing, honest).unwrap();

    let scoring = f.lease(w2, t0()).unwrap();
    let honest = f.scoring_receipt(w2, &scoring, &FITTING);
    for count in [0, 3, 5] {
        let mut receipt = honest.clone();
        receipt.scores = numbers(&vec![-1.0; count]);
        let err = send(w2, &scoring, receipt).unwrap_err();
        assert!(err.contains("instead of 4"), "{err}");
    }
    // A scorer can neither replace the text nor its labels.
    let replaced = f
        .broker
        .store_output(&w2.id(), &scoring.lease_id, b"other", t0());
    assert!(matches!(replaced, Err(BrokerError::Conflict(_))));
    let mut other = honest.clone();
    other.output_sha256 = sha256_hex(b"other");
    assert!(send(w2, &scoring, other).is_err());
    let mut relabeled = honest.clone();
    relabeled.metrics = BTreeMap::from([(PASS_RATE.to_string(), 1.0)]);
    let err = send(w2, &scoring, relabeled).unwrap_err();
    assert!(err.contains("metrics do not match"), "{err}");
    // Nor can anyone change the scores of an honest receipt.
    for change in [[10.0, 0.0], [0.0, 10.0]] {
        let mut altered = honest.clone();
        altered.scores[0].temperature += change[0];
        altered.scores[0].foreign += change[1];
        let altered = f
            .broker
            .submit_receipt(&w2.id(), &scoring.lease_id, &altered, t0());
        assert!(matches!(altered, Err(BrokerError::Unauthorized(_))));
    }
    send(w2, &scoring, honest).unwrap();
}

#[test]
fn only_the_holder_of_a_scoring_lease_may_read_the_text() {
    let f = guild(Audits::Always);
    let [w1, w2, w3, _] = &f.workers;
    f.submit(&manifest("job", 1, &by_likelihood()));
    let read = |node: &Node, lease: &Lease, now| {
        f.broker.output_to_score(&node.id(), &lease.lease_id, now)
    };
    let writing = f.lease(w1, t0()).unwrap();
    assert!(matches!(
        read(w1, &writing, t0()),
        Err(BrokerError::Conflict(_))
    ));
    f.broker
        .store_output(
            &w1.id(),
            &writing.lease_id,
            scored(0, 2, "").as_bytes(),
            t0(),
        )
        .unwrap();
    assert!(matches!(
        read(w1, &writing, t0()),
        Err(BrokerError::Conflict(_))
    ));
    let receipt = f.receipt(w1, &writing, &scored(0, 2, ""));
    f.broker
        .submit_receipt(&w1.id(), &writing.lease_id, &receipt, t0())
        .unwrap();

    let scoring = f.lease(w2, t0()).unwrap();
    let (file, sha256) = read(w2, &scoring, t0()).unwrap();
    assert_eq!(hex::encode(sha256), receipt.output_sha256);
    assert_eq!(std::fs::read_to_string(file).unwrap(), scored(0, 2, ""));
    assert!(matches!(
        read(w3, &scoring, t0()),
        Err(BrokerError::NotFound(_))
    ));
    assert!(matches!(
        read(w2, &scoring, scoring.expires_at),
        Err(BrokerError::Conflict(_))
    ));
}

// ---- Cancellation and publication -------------------------------------------

#[test]
fn cancelling_drops_idle_shards_and_honors_running_ones() {
    let f = guild(Audits::Always);
    let [w1, w2, ..] = &f.workers;
    let job = f.submit(&manifest("job", 4, ""));
    f.work(w1, "done", t0()); // awaiting an audit
    // The audit has priority, so ask as the worker who may not take it.
    let running = f.lease(w1, t0()).unwrap();

    let stranger = f.broker.cancel_job(&w1.id(), &job, &signed(t0()), t0());
    assert!(matches!(stranger, Err(BrokerError::Unauthorized(_))));
    let status = f.cancel(&job);
    assert_eq!((status.shards.failed, status.shards.verified), (2, 1));
    assert!(f.lease(w2, t0()).is_none());
    assert!(status.closed_at.is_none());

    f.finish(w1, &running, "done too", t0());
    f.broker.tick(t0()).unwrap();
    let status = f.status(&job);
    assert!(status.closed_at.is_some());
    assert!(close_to(f.balance(w1, t0()), 2.0));
    // Something was verified, so it still has to be published.
    assert_eq!(status.escrow.status, EscrowStatus::Locked);
    assert!(status.escrow.deadline.is_some());
    let again = f
        .broker
        .cancel_job(&f.alice.id(), &job, &signed(t0()), t0());
    assert!(matches!(again, Err(BrokerError::Conflict(_))));
}

#[test]
fn a_missed_deadline_forfeits_collateral_and_blocks_new_jobs() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let deadline = f.status(&job).escrow.deadline.unwrap();
    assert_eq!(deadline, t0() + Duration::hours(24));

    f.broker.tick(deadline).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Locked);
    let late = deadline + Duration::seconds(1);
    let claimed =
        f.broker
            .claim_publication(&f.alice.id(), &job, &signed(late), &claim(&artifact), late);
    assert!(matches!(
        claimed,
        Err(BrokerError::Ledger(LedgerError::PublicationTooLate(_)))
    ));
    f.broker.tick(late).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Forfeited);

    let blocked = f.submit_as(&f.alice, &manifest("next", 1, ""), late);
    assert!(matches!(
        blocked,
        Err(BrokerError::Ledger(LedgerError::RequesterSuspended))
    ));
    f.broker.reinstate_member(&f.alice.id()).unwrap();
    f.submit_as(&f.alice, &manifest("next", 1, ""), late)
        .unwrap();
}

#[test]
fn a_timely_claim_waits_for_the_operator() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let deadline = f.status(&job).escrow.deadline.unwrap();
    let send = |node: &Node, claim| {
        f.broker
            .claim_publication(&node.id(), &job, &signed(deadline), &claim, deadline)
    };

    let wrong = send(&f.alice, claim(&sha256_hex(b"something else")));
    assert!(matches!(wrong, Err(BrokerError::Conflict(_))));
    let stranger = send(&f.workers[0], claim(&artifact));
    assert!(matches!(stranger, Err(BrokerError::Unauthorized(_))));
    assert!(f.broker.confirm_publication(&job, deadline).is_err());

    send(&f.alice, claim(&artifact)).unwrap();
    let much_later = deadline + Duration::days(3);
    f.broker.tick(much_later).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Locked);

    // Rejecting after the deadline leaves no time for another claim.
    f.broker.reject_publication(&job).unwrap();
    f.broker.tick(much_later).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Forfeited);
}

fn refuted() -> Finding {
    Finding::Refuted("wrong license".to_string())
}

fn undecided() -> Finding {
    Finding::Undecided("no answer".to_string())
}

#[test]
fn a_report_names_a_file_at_a_commit() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let send = |revision: &str, path: &str| {
        let report = PublicationClaim {
            revision: revision.to_string(),
            path: path.to_string(),
            sha256: artifact.clone(),
        };
        f.broker
            .claim_publication(&f.alice.id(), &job, &signed(t0()), &report, t0())
    };
    let commit = "a".repeat(40);
    for revision in ["", "main", "a1b2c3d", "refs/pr/1"] {
        let sent = send(revision, "artifact.jsonl");
        assert!(matches!(sent, Err(BrokerError::Invalid(_))), "{revision}");
    }
    for path in ["", "/etc/passwd", "../x", "a//b", "a/../../x", "a?b", "a b"] {
        let sent = send(&commit, path);
        assert!(matches!(sent, Err(BrokerError::Invalid(_))), "{path}");
    }
    assert!(f.broker.due_checks(t0()).unwrap().is_empty());
    send(&commit, "data/artifact-1.0_b.jsonl").unwrap();
    assert_eq!(f.broker.due_checks(t0()).unwrap().len(), 1);
}

#[test]
fn a_copy_of_a_report_does_not_undo_its_correction() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let send = |path: &str, request: &SignedRequest| {
        let report = PublicationClaim {
            path: path.to_string(),
            ..claim(&artifact)
        };
        f.broker
            .claim_publication(&f.alice.id(), &job, request, &report, t0())
    };
    let reported = || f.status(&job).escrow.claim.map(|claim| claim.path);
    let first = signed(t0());
    send("wrong.jsonl", &first).unwrap();
    f.check(&refuted(), t0());
    // A copy of the current report changes nothing either, such as when to check it.
    send("wrong.jsonl", &first).unwrap();
    assert_eq!(f.check(&refuted(), t0()), 0);

    // The machine that sends the correction has a slower clock.
    let second = signed(t0() - Duration::seconds(59));
    send("right.jsonl", &second).unwrap();
    let copy = send("wrong.jsonl", &first);
    assert!(matches!(uncertain(copy), BrokerError::Conflict(_)));
    assert_eq!(reported().as_deref(), Some("right.jsonl"));

    // Nor does a copy bring back what an operator rejected. A new report does.
    f.broker.reject_publication(&job).unwrap();
    for (path, request) in [("wrong.jsonl", &first), ("right.jsonl", &second)] {
        let copy = send(path, request);
        assert!(
            matches!(uncertain(copy), BrokerError::Conflict(_)),
            "{path}"
        );
    }
    assert_eq!(reported(), None);
    send("right.jsonl", &signed(t0())).unwrap();
    assert_eq!(reported().as_deref(), Some("right.jsonl"));
    assert_eq!(f.check(&Finding::Confirmed, t0()), 1);
}

#[test]
fn a_confirmed_report_returns_the_collateral() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let before = f.balance(&f.alice, t0());
    let locked = f.status(&job).escrow.locked_ncu;
    f.report(&job, claim(&artifact), t0());

    assert_eq!(f.check(&Finding::Confirmed, t0()), 1);
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Settled);
    assert!(locked > 0.0 && close_to(f.balance(&f.alice, t0()), before + locked));
    assert_eq!(f.check(&Finding::Confirmed, t0()), 0);
}

#[test]
fn a_refuted_report_can_be_replaced_until_the_deadline() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    f.report(&job, claim(&artifact), t0());
    f.check(&refuted(), t0());
    let escrow = f.status(&job).escrow;
    assert_eq!(escrow.status, EscrowStatus::Locked);
    assert_eq!(escrow.problem.as_deref(), Some("wrong license"));
    // Not again right away, and then with the same result.
    assert_eq!(f.check(&refuted(), t0() + Duration::seconds(59)), 0);
    assert_eq!(f.check(&refuted(), t0() + Duration::seconds(60)), 1);

    let deadline = escrow.deadline.unwrap();
    f.report(&job, claim(&artifact), deadline);
    assert_eq!(f.status(&job).escrow.problem, None);
    assert_eq!(f.check(&Finding::Confirmed, deadline), 1);
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Settled);
}

#[test]
fn a_false_report_only_delays_the_forfeit_by_a_day() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let deadline = f.status(&job).escrow.deadline.unwrap();
    f.report(&job, claim(&artifact), deadline);
    f.check(&refuted(), deadline);
    let day_later = deadline + Duration::hours(24);
    f.check(&refuted(), day_later - Duration::seconds(1));
    f.broker.tick(day_later).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Locked);

    let latest = day_later + Duration::hours(6);
    assert_eq!(f.check(&refuted(), latest), 1);
    let escrow = f.status(&job).escrow;
    assert_eq!(escrow.status, EscrowStatus::Forfeited);
    assert_eq!(escrow.problem.as_deref(), Some("wrong license"));
    let blocked = f.submit_as(&f.alice, &manifest("next", 1, ""), latest);
    assert!(matches!(
        blocked,
        Err(BrokerError::Ledger(LedgerError::RequesterSuspended))
    ));
}

#[test]
fn an_undecided_report_waits_for_the_operator() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let deadline = f.status(&job).escrow.deadline.unwrap();
    f.report(&job, claim(&artifact), deadline);
    let months_later = deadline + Duration::days(90);
    f.check(&undecided(), deadline);
    assert_eq!(f.check(&undecided(), months_later), 1);
    f.broker.tick(months_later).unwrap();

    let waiting = f.broker.claimed_publications().unwrap();
    assert_eq!(waiting[0].escrow.problem.as_deref(), Some("no answer"));
    let settled = f.broker.confirm_publication(&job, months_later).unwrap();
    assert_eq!(settled.escrow.status, EscrowStatus::Settled);
    assert_eq!(settled.escrow.problem, None);
}

#[test]
fn a_finding_does_not_overrule_the_operator() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    f.report(&job, claim(&artifact), t0());
    let running = f.broker.due_checks(t0()).unwrap().remove(0);
    let settled = f.broker.confirm_publication(&job, t0()).unwrap();
    for finding in [refuted(), undecided(), Finding::Confirmed] {
        let recorded = f.broker.record_finding(&running, finding, t0());
        assert!(recorded.unwrap().is_none());
        assert_eq!(f.status(&job), settled);
    }
}

#[test]
fn an_outdated_finding_changes_nothing() {
    let f = guild(Audits::Never);
    let (job, artifact) = f.closed_job();
    let report = |minutes| f.report(&job, claim(&artifact), t0() + Duration::minutes(minutes));
    report(0);
    let first = f.broker.due_checks(t0()).unwrap().remove(0);

    // The requester replaced the report while the check was running.
    report(1);
    let outdated = |now| {
        let recorded = f.broker.record_finding(&first, Finding::Confirmed, now);
        recorded.unwrap().is_none()
    };
    assert!(outdated(t0()));
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Locked);

    // The operator decided in the meantime.
    f.broker.reject_publication(&job).unwrap();
    assert!(outdated(t0()));
    f.broker.tick(t0() + Duration::days(9)).unwrap();
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Forfeited);
    assert!(outdated(t0() + Duration::days(9)));
    assert_eq!(f.status(&job).escrow.status, EscrowStatus::Forfeited);
}
