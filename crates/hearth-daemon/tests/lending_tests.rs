//! Which shards a broker lends to a peer (RFC-0008 §4.1), with injected time.

use std::sync::atomic::{AtomicU32, Ordering};

use chrono::{DateTime, Duration, TimeZone, Utc};
use hearth_client::api::{Lease, LeaseRequest, SubmitJob};
use hearth_client::auth::{manifest_payload, sha256_hex};
use hearth_core::{Identity, Score, SecretKey, ShardReceipt, WorkloadPrimitive};
use hearth_daemon::{
    Broker, BrokerError, BrokerPolicy, GuildConfig, SignedRequest, create_missing_broker_key,
};
use rusqlite::types::FromSql;
use rusqlite::{Connection, params};
use tempfile::TempDir;

const HOME: &str = "guild.home.example";
const AWAY: &str = "guild.away.example";
const THIRD: &str = "guild.third.example";
const CUDA: &str = "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";
const MLX: &str = "mlx@sha256:2222222222222222222222222222222222222222222222222222222222222222";

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 25, 0, 0, 0).unwrap()
}

/// Somebody with a key, vouched for by a Guild.
#[derive(Clone)]
struct Node {
    identity: Identity,
    key: SecretKey,
}

fn node(name: &str, guild: &str, seed: u8) -> Node {
    let key = SecretKey::from_seed([seed; 32]);
    Node {
        identity: Identity::new(format!("github:{name}"), guild, key.public_key()),
        key,
    }
}

fn bob() -> Node {
    node("bob", AWAY, 20)
}

fn eve() -> Node {
    node("eve", AWAY, 21)
}

fn zoe() -> Node {
    node("zoe", THIRD, 22)
}

impl Node {
    fn id(&self) -> String {
        self.identity.canonical_id()
    }
}

/// A Guild with two peers. Alice wants work done, and there are four other members. The
/// dice want every result to be audited.
struct Home {
    dir: TempDir,
    config: GuildConfig,
    broker: Broker,
    alice: Node,
    members: [Node; 4],
}

fn open(config: &GuildConfig) -> Broker {
    Broker::with_dice(config.clone(), || Ok(0.0)).unwrap()
}

/// Nobody has asked for work yet.
fn sleeping_guild(change: impl Fn(&mut GuildConfig)) -> Home {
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
    let broker = open(&config);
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
    }
}

/// The same, but the first `awake` members have asked for work.
fn guild_with(awake: usize, change: impl Fn(&mut GuildConfig)) -> Home {
    let home = sleeping_guild(change);
    for member in &home.members[..awake] {
        assert!(home.lease(member, t0()).is_none());
    }
    home
}

fn guild(awake: usize) -> Home {
    guild_with(awake, |_| ())
}

fn offer() -> LeaseRequest {
    LeaseRequest {
        runtimes: vec![CUDA.to_string(), MLX.to_string()],
        vram_gb: 24,
        primitives: vec![],
    }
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

/// A job with one item per shard, four texts per item, and 1 NCU per shard. An audit of
/// a shard costs 2 NCU.
fn manifest(name: &str, items: u32) -> String {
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

fn text(item: u32, style: &str) -> String {
    (0..4)
        .map(|rollout| {
            format!(
                r#"{{"item":{item},"rollout":{rollout},"text":"{style}{rollout}","finish_reason":"stop"}}"#
            ) + "\n"
        })
        .collect()
}

/// Scores of four texts that the model wrote, and somebody's who has not looked at them.
const FITTING: [f64; 4] = [-4.0, 1.0, -2.0, -6.0];
const MADE_UP: [f64; 4] = [-1.0, -1.0, -1.0, -1.0];

impl Home {
    fn submit(&self, manifest: &str) -> String {
        self.submit_for(&self.alice, manifest)
    }

    fn submit_for(&self, requester: &Node, manifest: &str) -> String {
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

    fn lease_with(&self, node: &Node, offer: &LeaseRequest, now: DateTime<Utc>) -> Option<Lease> {
        self.broker
            .request_lease(&node.id(), &signed(now), offer, now)
            .unwrap()
    }

    fn lease(&self, node: &Node, now: DateTime<Utc>) -> Option<Lease> {
        self.lease_with(node, &offer(), now)
    }

    fn try_lend(&self, worker: &Node, now: DateTime<Utc>) -> Result<Option<Lease>, BrokerError> {
        self.broker
            .request_lease_for_peer(&worker.identity, &signed(now), &offer(), now)
    }

    /// What a worker of a peer gets.
    fn lend(&self, worker: &Node, now: DateTime<Utc>) -> Option<Lease> {
        self.try_lend(worker, now).unwrap()
    }

    fn cancel(&self, job: &str, now: DateTime<Utc>) {
        let request = signed(now);
        let cancelled = self.broker.cancel_job(&self.alice.id(), job, &request, now);
        cancelled.unwrap();
    }

    fn give_up(&self, holder: &str, lease: &Lease, now: DateTime<Utc>) {
        self.broker
            .release_lease(holder, &lease.lease_id, &signed(now), now)
            .unwrap();
    }

    fn hand_in(&self, member: &Node, lease: &Lease, output: &str, scores: &[f64]) {
        let score = |&temperature| Score::from([temperature, 0.0]);
        let receipt = ShardReceipt {
            lease_id: lease.lease_id.clone(),
            job_id: lease.job_id.clone(),
            shard_index: lease.shard_index,
            worker: member.identity.clone(),
            runtime: lease.runtime.clone(),
            output_sha256: sha256_hex(output.as_bytes()),
            metrics: [].into(),
            scores: scores.iter().map(score).collect(),
            signature: String::new(),
        }
        .signed(&member.key);
        self.broker
            .submit_receipt(&member.identity, &lease.lease_id, &receipt, t0())
            .unwrap();
    }

    /// Let a member write the text of the next shard. Returns the text.
    fn write(&self, member: &Node) -> String {
        let lease = self.lease(member, t0()).expect("a shard to write");
        assert_eq!(lease.output_to_score, None);
        let output = text(lease.items_start, "text ");
        self.broker
            .store_output(&member.id(), &lease.lease_id, output.as_bytes(), t0())
            .unwrap();
        self.hand_in(member, &lease, &output, &[]);
        output
    }

    fn score(&self, member: &Node, output: &str, scores: &[f64]) {
        let lease = self.lease(member, t0()).expect("a text to score");
        assert_eq!(lease.output_to_score, Some(sha256_hex(output.as_bytes())));
        self.hand_in(member, &lease, output, scores);
    }

    /// Pretend that a lease ended like this. It counts for `holder`.
    fn past(&self, holder: &str, at: (&str, u32), state: &str, scoring: bool, end: DateTime<Utc>) {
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
    fn stay_awake(&self, now: DateTime<Utc>) {
        let change = "UPDATE offers SET asked_at = ?1";
        let changed = self.db().execute(change, [now.timestamp_millis()]);
        assert_ne!(changed.unwrap(), 0);
    }

    fn open_case(&self, member: &Node) {
        let change = "UPDATE members SET open_cases = 1 WHERE id = ?1";
        assert_eq!(self.db().execute(change, [member.id()]).unwrap(), 1);
    }

    fn reserved(&self) -> f64 {
        let alice = self.broker.member_status(&self.alice.id(), t0());
        alice.unwrap().reserved_ncu
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.path().join("data/guild.db")).unwrap()
    }

    fn read<T: FromSql>(&self, query: &str) -> T {
        self.db().query_row(query, [], |row| row.get(0)).unwrap()
    }
}

/// Whether the broker says no, and why, instead of having no work.
fn refusal(answer: Result<Option<Lease>, BrokerError>) -> String {
    answer.unwrap_err().to_string()
}

// ---- What a peer gets -------------------------------------------------------

#[test]
fn a_lease_says_who_works_and_for_whom_it_counts() {
    let home = guild(3);
    let job = home.submit(&manifest("job", 2));
    let lease = home.lend(&bob(), t0()).unwrap();
    assert_eq!((lease.job_id, lease.shard_index), (job, 0));
    assert_eq!((lease.output_to_score, lease.quoted_ncu), (None, 1.0));
    // The shard, and an audit that will be needed.
    assert_eq!(home.reserved(), 3.0);

    let (worker, holder, key): (String, String, Option<String>) = home
        .db()
        .query_row(
            "SELECT worker_id, holder, worker_key FROM leases",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((worker, holder.as_str()), (bob().id(), AWAY));
    assert_eq!(key, Some(bob().identity.public_key));
    // Without the key, nobody could check a receipt. With it, this is not a member.
    for change in ["worker_key = NULL", "holder = worker_id"] {
        let change = format!("UPDATE leases SET {change}");
        let err = home.db().execute(&change, []).unwrap_err().to_string();
        assert!(err.contains("CHECK"), "{err}");
    }
    // Nobody at home vouches for this worker.
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM members"), 5);
}

#[test]
fn nobody_gets_what_they_cannot_run() {
    let with = |vram_gb, runtime: &str, primitive| LeaseRequest {
        runtimes: vec![runtime.to_string()],
        vram_gb,
        primitives: vec![primitive],
    };
    for (offer, fits) in [
        (with(16, CUDA, WorkloadPrimitive::DataSynth), true),
        (with(15, CUDA, WorkloadPrimitive::DataSynth), false),
        (with(16, MLX, WorkloadPrimitive::DataSynth), false),
        (with(16, CUDA, WorkloadPrimitive::EvalShard), false),
    ] {
        let home = guild(3);
        home.submit(&manifest("job", 2));
        let lent = home
            .broker
            .request_lease_for_peer(&bob().identity, &signed(t0()), &offer, t0());
        assert_eq!(lent.unwrap().is_some(), fits, "{offer:?}");
        let lease = home.lease_with(&home.members[0], &offer, t0());
        assert_eq!(lease.is_some(), fits, "{offer:?}");
    }
}

#[test]
fn a_job_stays_at_home_unless_its_manifest_says_otherwise() {
    let home = guild(3);
    home.submit(&manifest("job", 1).replace("peers = true", ""));
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lease(&home.members[0], t0()).is_some());
    let shared = home.submit(&manifest("shared", 1));
    assert_eq!(home.lend(&bob(), t0()).unwrap().job_id, shared);
}

#[test]
fn nothing_of_a_cancelled_job_is_lent() {
    for is_cancelled in [false, true] {
        let home = guild(4);
        // Others still look at a text from somebody with a case after a cancellation.
        home.open_case(&home.members[0]);
        let job = home.submit(&manifest("job", 1));
        home.write(&home.members[0]);
        if is_cancelled {
            let request = signed(t0());
            let cancel = home
                .broker
                .cancel_job(&home.alice.id(), &job, &request, t0());
            assert_eq!(cancel.unwrap().closed_at, None);
        }
        assert_eq!(home.lend(&bob(), t0()).is_some(), !is_cancelled);
        assert_eq!(home.lease(&home.members[1], t0()).is_some(), is_cancelled);
    }
}

#[test]
fn only_a_known_guild_gets_work_for_somebody_with_a_name() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let stranger = node("bob", "guild.nobody.example", 20);
    assert_eq!(refusal(home.try_lend(&stranger, t0())), "unknown peer");
    // Our own members ask for themselves.
    let own = node("bob", HOME, 20);
    assert_eq!(refusal(home.try_lend(&own, t0())), "unknown peer");
    let mut nameless = bob();
    nameless.identity.handle = "bob".to_string();
    assert!(refusal(home.try_lend(&nameless, t0())).contains("bob"));
    let mut keyless = bob();
    keyless.identity.public_key = "ed25519:00".to_string();
    assert!(refusal(home.try_lend(&keyless, t0())).contains("key"));
    assert!(home.lend(&bob(), t0()).is_some());
}

// ---- Enough members to check it (point 3) -----------------------------------

#[test]
fn a_peer_gets_work_only_if_three_members_can_check_it() {
    for awake in 0..=4 {
        let home = guild(awake);
        // Whoever pays for the work does not score it.
        assert!(home.lease(&home.alice, t0()).is_none());
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), awake >= 3, "{awake}");
    }
}

#[test]
fn members_count_if_they_could_score_this_job() {
    let other = LeaseRequest {
        primitives: vec![WorkloadPrimitive::EvalShard],
        ..offer()
    };
    let mixed = LeaseRequest {
        primitives: vec![WorkloadPrimitive::EvalShard, WorkloadPrimitive::DataSynth],
        ..offer()
    };
    let foreign = LeaseRequest {
        runtimes: vec![MLX.to_string()],
        ..offer()
    };
    let small = |vram_gb| LeaseRequest { vram_gb, ..offer() };
    for (third, counts) in [
        (offer(), true),
        (mixed, true),
        (other, false),
        (foreign, false),
        (small(16), true),
        (small(15), false),
    ] {
        let home = guild(2);
        assert!(home.lease_with(&home.members[2], &third, t0()).is_none());
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), counts, "{third:?}");
    }
}

#[test]
fn two_machines_do_not_add_up_to_one_that_can_score() {
    let home = guild(2);
    let m3 = &home.members[2];
    let small = LeaseRequest {
        vram_gb: 8,
        ..offer()
    };
    let foreign = LeaseRequest {
        runtimes: vec![MLX.to_string()],
        ..offer()
    };
    assert!(home.lease_with(m3, &small, t0()).is_none());
    assert!(home.lease_with(m3, &foreign, t0()).is_none());
    home.submit(&manifest("job", 1));
    assert!(home.lend(&bob(), t0()).is_none());
}

#[test]
fn whoever_offers_both_runtimes_of_a_job_is_one_member() {
    let both = format!("runtimes = [\"{CUDA}\", \"{MLX}\"]");
    let manifest = manifest("job", 1).replace(&format!("runtimes = [\"{CUDA}\"]"), &both);
    let ask = |member: &Node, runtime: &str, home: &Home| {
        let offer = LeaseRequest {
            runtimes: vec![runtime.to_string()],
            ..offer()
        };
        assert!(home.lease_with(member, &offer, t0()).is_none());
    };
    for (third, is_approved, is_lent) in [
        (None, true, false),
        (Some(CUDA), true, true),
        (Some(MLX), true, true),
        // The Guild has dropped the runtime since the member offered it.
        (Some(MLX), false, false),
        (Some(CUDA), false, true),
    ] {
        let mut home = guild(2);
        if let Some(runtime) = third {
            ask(&home.members[2], runtime, &home);
        }
        home.submit(&manifest);
        if !is_approved {
            home.config.approved_runtimes.retain(|name| name != MLX);
            home.broker = open(&home.config);
        }
        let lease = home.lend(&bob(), t0());
        assert_eq!(lease.is_some(), is_lent, "{third:?} {is_approved}");
    }
}

#[test]
fn a_small_machine_does_not_hide_a_large_one_for_a_day() {
    let home = guild(2);
    let m3 = &home.members[2];
    let ask = |vram_gb, hours| {
        let offer = LeaseRequest { vram_gb, ..offer() };
        let lease = home.lease_with(m3, &offer, t0() + Duration::hours(hours));
        assert!(lease.is_none());
    };
    let is_lent = |hours| {
        let now = t0() + Duration::hours(hours);
        for member in &home.members[..2] {
            assert!(home.lease_with(member, &offer(), now).is_none());
        }
        let job = home.submit(&manifest(&format!("job {hours}"), 1));
        let lease = home.lend(&bob(), now);
        if let Some(lease) = &lease {
            home.give_up(AWAY, lease, now);
        }
        home.cancel(&job, now);
        lease.is_some()
    };
    ask(8, 0);
    assert!(!is_lent(0));
    ask(24, 1);
    ask(8, 2);
    assert!(is_lent(3));
    ask(8, 24);
    assert!(is_lent(24));
    // The large one has not asked for a day, and the small one goes on.
    ask(8, 25);
    assert!(!is_lent(25));
    // Asking again is enough.
    ask(16, 26);
    ask(16, 40);
    assert!(is_lent(60));
}

#[test]
fn whoever_makes_up_offers_only_hides_their_own() {
    let home = guild(3);
    let [m1, .., m4] = &home.members;
    for vram_gb in 0..200 {
        // Neither of these makes one offer look like many.
        let runtimes = vec![CUDA.to_string(); vram_gb as usize];
        let strange = [vec![format!("unknown {vram_gb}")], runtimes].concat();
        let offer = LeaseRequest {
            runtimes: strange,
            vram_gb,
            primitives: vec![WorkloadPrimitive::EvalShard; vram_gb as usize],
        };
        assert!(home.lease_with(m4, &offer, t0()).is_none());
    }
    let rows = |member: &Node| -> u32 {
        let count = "SELECT COUNT(*) FROM offers WHERE member_id = ?1";
        let count = home.db().query_row(count, [member.id()], |row| row.get(0));
        count.unwrap()
    };
    // Two runtimes and four primitives, or one of each.
    assert_eq!((rows(m1), rows(m4)), (8, 1));
    home.submit(&manifest("job", 1));
    assert!(home.lend(&bob(), t0()).is_some(), "the others still count");
}

#[test]
fn an_offer_from_the_future_does_not_count() {
    // The clock of the broker was wrong for a while.
    let home = sleeping_guild(|_| ());
    for member in &home.members {
        let wrong = t0() + Duration::days(400);
        assert!(home.lease(member, wrong).is_none());
    }
    home.submit(&manifest("job", 1));
    for (index, member) in home.members[..3].iter().enumerate() {
        assert!(home.lend(&bob(), t0()).is_none(), "{index}");
        let small = LeaseRequest {
            vram_gb: 16,
            ..offer()
        };
        let lease = home.lease_with(member, &small, t0()).unwrap();
        home.give_up(&member.id(), &lease, t0());
    }
    assert!(home.lend(&bob(), t0()).is_some());
}

#[test]
fn members_count_if_they_could_still_score_this_shard() {
    for (state, scoring, could) in [
        ("outvoted", false, false),
        ("outvoted", true, false),
        ("released", true, false),
        ("lapsed", true, false),
        ("unpaid", true, false),
        // They wrote a text that did not count, or gave up writing one.
        ("unpaid", false, true),
        ("released", false, true),
        ("lapsed", false, true),
        // They found that somebody else was wrong.
        ("paid", true, true),
    ] {
        let with_past = |awake, members: usize| {
            let home = guild(awake);
            let job = home.submit(&manifest("job", 2));
            for member in &home.members[..members] {
                // Twice the same is not two members.
                for _ in 0..2 {
                    home.past(&member.id(), (&job, 0), state, scoring, t0());
                }
            }
            home
        };
        let what = format!("{state} {scoring}");
        for (awake, members, enough) in [(3, 1, could), (4, 1, true), (4, 2, could)] {
            let lease = with_past(awake, members).lend(&bob(), t0()).unwrap();
            // The other shard is as good as new.
            assert_eq!(lease.shard_index, u32::from(!enough), "{what}");
        }
        // Somebody who does not count anyway makes no difference.
        let home = guild(3);
        let job = home.submit(&manifest("job", 2));
        home.past(&home.members[3].id(), (&job, 0), state, scoring, t0());
        assert_eq!(home.lend(&bob(), t0()).unwrap().shard_index, 0, "{what}");

        // The broker would really ask them, or not.
        let home = with_past(3, 1);
        home.write(&home.members[3]);
        let lease = home.lease(&home.members[0], t0()).unwrap();
        assert_eq!(lease.output_to_score.is_some(), could, "{what}");
    }
}

#[test]
fn members_count_for_a_day_after_they_asked() {
    for (hours, counts) in [(23, true), (24, false)] {
        let home = guild(3);
        home.submit(&manifest("job", 1));
        let later = t0() + Duration::hours(hours);
        assert_eq!(home.lend(&bob(), later).is_some(), counts);
    }
    // A copy of what they sent does not make them look awake.
    let home = guild(2);
    let m3 = &home.members[2];
    let ask = signed(t0());
    let send = |now| {
        let answer = home.broker.request_lease(&m3.id(), &ask, &offer(), now);
        answer.map(|lease| lease.is_some())
    };
    assert!(!send(t0()).unwrap());
    let later = t0() + Duration::hours(20);
    for member in &home.members[..2] {
        assert!(home.lease(member, later).is_none());
    }
    home.submit(&manifest("job", 1));
    assert!(send(later).is_err());
    assert!(home.lend(&bob(), later + Duration::hours(5)).is_none());
}

#[test]
fn a_member_with_a_case_does_not_count() {
    for has_case in [false, true] {
        let home = guild(3);
        if has_case {
            home.open_case(&home.members[2]);
        }
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), !has_case);
    }
}

// ---- How much a peer holds (point 4) ----------------------------------------

#[test]
fn a_peer_holds_a_bounded_number_of_leases() {
    let limit = |config: &mut GuildConfig| config.peers[0].max_open_shards = 2;
    let home = guild_with(4, limit);
    let job = home.submit(&manifest("job", 5));
    // Texts and scores count alike, no matter which worker has them.
    home.write(&home.members[0]);
    let score = home.lend(&bob(), t0()).unwrap();
    assert!(score.output_to_score.is_some());
    assert_eq!(home.lend(&eve(), t0()).unwrap().output_to_score, None);
    for worker in [bob(), eve()] {
        assert_eq!(
            refusal(home.try_lend(&worker, t0())),
            "too many open shards"
        );
    }
    // Another peer has a limit of its own.
    assert!(home.lend(&zoe(), t0()).is_some());

    // A result that nobody has decided about still counts. One that is decided does not.
    let set = |state: &str| {
        let change = "UPDATE leases SET state = ?1 WHERE id = ?2";
        let changed = home.db().execute(change, [state, &score.lease_id]);
        assert_eq!(changed.unwrap(), 1);
    };
    set("submitted");
    assert_eq!(refusal(home.try_lend(&bob(), t0())), "too many open shards");
    set("paid");
    assert_eq!(home.lend(&bob(), t0()).unwrap().job_id, job);
}

#[test]
fn a_file_cannot_set_a_limit_that_does_nothing_yet() {
    let home = guild(0);
    assert_eq!(home.config.peers[0].max_open_shards, 16);
    let path = home.dir.path().join("guild.toml");
    let text = std::fs::read_to_string(&path).unwrap() + "max_open_shards = 2\n";
    std::fs::write(&path, text).unwrap();
    let err = GuildConfig::load(&path).unwrap_err().to_string();
    assert!(err.contains("max_open_shards"), "{err}");
}

// ---- Credit (point 5) -------------------------------------------------------

#[test]
fn a_requester_has_to_have_credit_for_the_audit_as_well() {
    // The escrow takes 0.5 NCU, the shard 1, and the audit 2.
    for (limit, is_enough) in [(-3.5, true), (-3.4, false)] {
        let home = guild_with(3, |config| {
            config.policy = BrokerPolicy {
                overdraft_limit_ncu: limit,
                ..BrokerPolicy::default()
            }
        });
        home.submit(&manifest("job", 1));
        assert_eq!(home.lend(&bob(), t0()).is_some(), is_enough);
        // At home, one audit may go beyond the limit.
        assert_eq!(home.lease(&home.members[0], t0()).is_some(), !is_enough);
        assert_eq!(home.reserved(), 3.0);
    }
}

#[test]
fn a_peer_needs_no_more_credit_to_score() {
    let home = guild_with(4, |config| config.policy.overdraft_limit_ncu = -1.6);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    assert_eq!(home.reserved(), 3.0);
    assert!(home.lend(&bob(), t0()).unwrap().output_to_score.is_some());
    assert_eq!(home.reserved(), 3.0);
}

// ---- One name per person (point 6) ------------------------------------------

#[test]
fn members_work_under_their_own_name() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    // Alice could turn a debt here into credit there, or somebody could pass as her.
    for (name, seed) in [
        ("alice", 1),
        ("alice", 30),
        ("Alice", 30),
        ("other", 1),
        ("m1", 30),
    ] {
        let refused = refusal(home.try_lend(&node(name, AWAY, seed), t0()));
        assert!(refused.contains("under their own name"), "{refused}");
    }
    assert!(home.lend(&node("other", AWAY, 30), t0()).is_some());
}

// ---- Scores from a peer -----------------------------------------------------

#[test]
fn a_peer_gives_one_of_the_first_two_scores() {
    for scores in 0..=2 {
        let home = guild(4);
        home.submit(&manifest("job", 1));
        let output = home.write(&home.members[0]);
        let given = [FITTING, MADE_UP];
        for (member, scores) in home.members[1..].iter().zip(&given[..scores]) {
            home.score(member, &output, scores);
        }
        // A third score blames somebody, so it is up to a member.
        let lent = home.lend(&bob(), t0());
        assert_eq!(lent.is_some(), scores < 2, "{scores}");
        if let Some(lease) = lent {
            assert_eq!(lease.output_to_score, Some(sha256_hex(output.as_bytes())));
        } else {
            assert!(home.lease(&home.members[3], t0()).is_some());
        }
    }
}

#[test]
fn a_peer_scores_a_text_only_if_three_others_could() {
    // The first of four members writes. Who falls asleep, and is the text lent?
    for (asleep, is_lent) in [(None, true), (Some(3), false), (Some(0), true)] {
        // Whoever has scored it already is one of the three.
        for scores in 0..2 {
            let home = guild(4);
            home.submit(&manifest("job", 2));
            let output = home.write(&home.members[0]);
            if scores > 0 {
                home.score(&home.members[1], &output, &FITTING);
            }
            if let Some(member) = asleep {
                let change = "DELETE FROM offers WHERE member_id = ?1";
                let member: &Node = &home.members[member];
                assert_ne!(home.db().execute(change, [member.id()]).unwrap(), 0);
            }
            let lease = home.lend(&bob(), t0()).unwrap();
            let expected = is_lent.then(|| sha256_hex(output.as_bytes()));
            assert_eq!(lease.output_to_score, expected, "{asleep:?} {scores}");
            // If it does not get the text, it can still write the other shard.
            assert_eq!(lease.shard_index, u32::from(!is_lent));
        }
    }
}

#[test]
fn a_peer_is_asked_once_whoever_works_for_it() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    let lease = home.lend(&bob(), t0()).unwrap();
    home.give_up(AWAY, &lease, t0());
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(
        home.lend(&eve(), t0()).is_none(),
        "she is from the same Guild"
    );
    assert!(home.lend(&zoe(), t0()).is_some());
}

#[test]
fn whoever_read_a_dropped_text_for_a_peer_does_not_write_the_next_one() {
    let home = guild(4);
    home.submit(&manifest("job", 1));
    // Nobody looks at the text of somebody with an open case, so the shard starts over.
    home.open_case(&home.members[0]);
    home.write(&home.members[0]);
    let score = home.lend(&bob(), t0()).unwrap();
    assert!(score.output_to_score.is_some());
    home.give_up(AWAY, &score, t0());

    let later = t0() + Duration::hours(24);
    for member in &home.members[1..] {
        // They are awake, but do not write it either.
        let lease = home.lease(member, later).unwrap();
        assert_eq!(lease.output_to_score, None, "it starts over");
        home.give_up(&member.id(), &lease, later);
    }
    assert!(home.lend(&bob(), later).is_none());
    assert!(home.lend(&eve(), later).is_none(), "he could have told her");
    let lease = home.lend(&zoe(), later).unwrap();
    assert_eq!(lease.output_to_score, None);
}

#[test]
fn a_peer_that_only_gives_up_texts_gets_no_more_for_a_day() {
    // The texts wait for three days.
    let patient = |config: &mut GuildConfig| config.policy.audit_window_hours = 72;
    let home = guild_with(4, patient);
    home.submit(&manifest("job", 8));
    for _ in 0..6 {
        home.write(&home.members[0]);
    }
    // They take turns. Each of them has only one try at a text.
    let ask = |worker: &Node, now| home.lend(worker, now).unwrap();
    for (minutes, worker) in [(0, bob()), (1, eve()), (2, node("new", AWAY, 23))] {
        let now = t0() + Duration::minutes(minutes);
        let lease = ask(&worker, now);
        assert!(lease.output_to_score.is_some());
        home.give_up(AWAY, &lease, now);
    }
    let later = t0() + Duration::hours(24);
    for now in [t0() + Duration::minutes(3), later - Duration::minutes(1)] {
        // They can still write, and others can still score.
        let lease = ask(&bob(), now);
        assert_eq!(lease.output_to_score, None);
        home.give_up(AWAY, &lease, now);
        let lease = ask(&zoe(), now);
        assert!(lease.output_to_score.is_some());
        home.give_up(THIRD, &lease, now);
    }
    // The first one was a day ago.
    home.stay_awake(later);
    assert!(ask(&bob(), later).output_to_score.is_some());
    // A member who does the same only loses their own chance.
    for _ in 0..5 {
        let lease = home.lease(&home.members[1], later).unwrap();
        assert!(lease.output_to_score.is_some());
        home.give_up(&home.members[1].id(), &lease, later);
    }
}

#[test]
fn a_requester_cannot_keep_a_peer_away_from_the_texts_of_others() {
    let home = guild(4);
    assert!(home.lease(&home.alice, t0()).is_none());
    let [writer, .., mallory] = &home.members;
    // Nobody can score these, whatever the manifest says.
    let trap = home.submit_for(mallory, &manifest("trap", 4));
    for _ in 0..4 {
        home.write(writer);
    }
    let next_text = || {
        let lease = home.lend(&bob(), t0())?;
        assert!(lease.output_to_score.is_some());
        home.give_up(AWAY, &lease, t0());
        Some(lease.job_id)
    };
    for _ in 0..3 {
        assert_eq!(next_text().as_ref(), Some(&trap));
    }
    assert_eq!(next_text(), None, "it has tried often enough");
    let honest = home.submit(&manifest("job", 1));
    home.write(writer);
    assert_eq!(next_text(), Some(honest));
}

#[test]
fn all_jobs_of_a_requester_count_together() {
    // The peer gives up one text in each of three jobs. Does it get one of the last job?
    for (makes_up, is_lent) in [(false, false), (true, true)] {
        let home = guild(4);
        for index in 0..4 {
            let job = home.submit(&manifest(&format!("job {index}"), 1));
            let state = if index < 3 { "released" } else { "paid" };
            if index < 3 || makes_up {
                home.past(AWAY, (&job, 0), state, true, t0());
            }
        }
        home.db()
            .execute("UPDATE jobs SET closed_at = 0", [])
            .unwrap();
        home.submit(&manifest("last", 1));
        home.write(&home.members[0]);
        assert_eq!(home.lend(&bob(), t0()).is_some(), is_lent);
    }
}

#[test]
fn every_requester_counts_alone() {
    // What the peer did with the texts of Alice and of somebody else, and whether it gets
    // the next one of Alice.
    for (of_alice, of_other, is_lent) in [
        (&["lapsed"; 2][..], &["lapsed"; 2][..], true),
        (&["lapsed"; 2], &["paid"; 2], true),
        (&["lapsed"; 3], &["paid"; 3], false),
    ] {
        let home = guild(4);
        let [writer, .., other] = &home.members;
        let theirs = home.submit_for(other, &manifest("theirs", 3));
        let hers = home.submit(&manifest("hers", 3));
        for (job, states) in [(&hers, of_alice), (&theirs, of_other)] {
            for (index, state) in (0..).zip(states) {
                home.past(AWAY, (job, index), state, true, t0());
            }
        }
        home.db()
            .execute("UPDATE jobs SET closed_at = 0", [])
            .unwrap();
        home.submit(&manifest("next", 1));
        home.write(writer);
        let lease = home.lend(&bob(), t0());
        assert_eq!(lease.is_some(), is_lent, "{of_alice:?} {of_other:?}");
    }
}

#[test]
fn a_peer_that_fails_now_and_then_still_gets_texts() {
    let given_up = ["released", "lapsed", "released"];
    for (others, is_lent) in [
        (&[][..], false),
        (&["submitted"], true),
        (&["paid"], true),
        // Nobody else came, or it was set aside.
        (&["unpaid"], true),
        // A lie does not make up for anything.
        (&["outvoted"], false),
        (&["paid", "lapsed"], false),
    ] {
        // Nor does it matter what a wrong clock says.
        for end in [t0(), t0() + Duration::days(400)] {
            let home = guild(4);
            let elsewhere = home.submit(&manifest("elsewhere", 5));
            home.submit(&manifest("job", 1));
            let states = given_up.iter().chain(others);
            for (index, state) in (0..).zip(states.clone()) {
                // It wrote these. That says nothing about scores.
                home.past(AWAY, (&elsewhere, index), state, false, t0());
            }
            home.cancel(&elsewhere, t0());
            home.write(&home.members[0]);
            for (index, state) in (0..).zip(states) {
                home.past(AWAY, (&elsewhere, index), state, true, end);
            }
            let is_lent = is_lent || end > t0();
            assert_eq!(home.lend(&bob(), t0()).is_some(), is_lent, "{others:?}");
        }
    }
}

// ---- Giving up (RFC-0002 §4) ------------------------------------------------

#[test]
fn workers_of_a_peer_give_up_as_one() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    for worker in [bob(), eve()] {
        let lease = home.lend(&worker, t0()).unwrap();
        home.give_up(AWAY, &lease, t0());
    }
    // Two attempts are enough for an hour, although each of them had only one.
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lend(&node("new", AWAY, 23), t0()).is_none());
    let lease = home.lend(&zoe(), t0()).unwrap();
    home.give_up(THIRD, &lease, t0());
    assert!(home.lease(&home.members[0], t0()).is_some());
}

#[test]
fn a_peer_that_only_gives_up_is_kept_away_from_the_job() {
    let home = guild(3);
    home.submit(&manifest("job", 10));
    assert!(home.lease(&home.members[0], t0()).is_some());
    for seed in 30..33 {
        let worker = node(&format!("w{seed}"), AWAY, seed);
        let lease = home.lend(&worker, t0()).unwrap();
        home.give_up(AWAY, &lease, t0());
    }
    assert!(home.lend(&bob(), t0()).is_none());
    assert!(home.lend(&zoe(), t0()).is_some());
    let later = t0() + Duration::minutes(61);
    assert!(home.lend(&bob(), later).is_some());
}

#[test]
fn a_peer_cannot_fail_a_shard_alone() {
    let home = guild(3);
    // Somebody at home works on something else, so they could take over.
    home.submit(&manifest("elsewhere", 1).replace("peers = true", ""));
    assert!(home.lease(&home.members[0], t0()).is_some());
    let job = home.submit(&manifest("job", 1));
    let try_and_fail = |worker: &Node, hours| {
        let now = t0() + Duration::hours(hours);
        let lease = home.lend(worker, now).expect("the shard");
        home.give_up(&worker.identity.guild_domain, &lease, now);
        home.broker.job_status(&job).unwrap().shards.failed
    };
    // Each time somebody else, but always from the same Guild. Five are too many.
    for (attempt, seed) in (0..8).zip(30..) {
        let worker = node(&format!("w{seed}"), AWAY, seed);
        assert_eq!(try_and_fail(&worker, 2 * attempt), 0);
    }
    assert_eq!(try_and_fail(&zoe(), 16), 0);
    assert_eq!(try_and_fail(&zoe(), 18), 1);
}

#[test]
fn a_job_ends_although_only_one_peer_tries_it() {
    // Nobody else has had a lease, or they had one, but none of this job for a day.
    for (others, age) in [(false, 0), (true, 25)] {
        let home = guild(3);
        let elsewhere = home.submit(&manifest("elsewhere", 1));
        home.cancel(&elsewhere, t0());
        let job = home.submit(&manifest("job", 1));
        let mut now = t0() + Duration::hours(age);
        for seed in 30..35 {
            assert_eq!(home.broker.job_status(&job).unwrap().shards.failed, 0);
            home.stay_awake(now);
            if others {
                let member = home.members[0].id();
                home.past(&member, (&elsewhere, 0), "paid", false, now);
            }
            // Other workers of the same peer are not somebody else.
            let worker = node(&format!("w{seed}"), AWAY, seed);
            let lease = home.lend(&worker, now).unwrap();
            home.give_up(AWAY, &lease, now);
            now += Duration::hours(2);
        }
        assert_eq!(home.broker.job_status(&job).unwrap().shards.failed, 1);
    }
}

#[test]
fn a_peer_cannot_take_over_a_job_that_stays_at_home() {
    // The first member is the only one who works, except for the peer.
    for (peers, may_take_over) in [("peers = true", true), ("", false)] {
        let home = guild(3);
        let [m1, ..] = &home.members;
        let elsewhere = home.submit(&manifest("elsewhere", 1));
        home.cancel(&elsewhere, t0());
        home.past(AWAY, (&elsewhere, 0), "paid", false, t0());
        let job = home.submit(&manifest("job", 4).replace("peers = true", peers));
        for _ in 0..3 {
            let lease = home.lease(m1, t0()).unwrap();
            home.give_up(&m1.id(), &lease, t0());
        }
        // Somebody else has an hour to take the rest, if there is anybody.
        let lease = home.lease(m1, t0());
        assert_eq!(lease.is_none(), may_take_over);

        let mut now = t0();
        let failed = || home.broker.job_status(&job).unwrap().shards.failed;
        for _ in 0..40 {
            now += Duration::minutes(30);
            if let Some(lease) = home.lease(m1, now) {
                home.give_up(&m1.id(), &lease, now);
            }
        }
        assert_eq!(failed() == 0, may_take_over, "{}", failed());
    }
}

// ---- Whose lease it is ------------------------------------------------------

#[test]
fn only_the_peer_that_got_a_lease_may_use_it() {
    let home = guild(4);
    home.submit(&manifest("job", 2));
    let output = home.write(&home.members[0]);
    let lease = home.lend(&bob(), t0()).unwrap();
    let id = &lease.lease_id;
    let member = home.members[1].id();
    // The worker deals with the broker at home.
    for other in [THIRD, HOME, &member, &bob().id(), &home.alice.id()] {
        let renewed = home.broker.renew_lease(other, id, &signed(t0()), t0());
        assert_eq!(renewed.unwrap_err().to_string(), "unknown lease");
        assert!(home.broker.output_to_score(other, id, t0()).is_err());
        assert!(home.broker.store_output(other, id, b"", t0()).is_err());
        let released = home.broker.release_lease(other, id, &signed(t0()), t0());
        assert_eq!(released.unwrap_err().to_string(), "unknown lease");
    }
    let file = home.broker.output_to_score(AWAY, id, t0()).unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), output);
    let later = t0() + Duration::minutes(4);
    let until = home.broker.renew_lease(AWAY, id, &signed(later), later);
    assert_eq!(until.unwrap(), later + Duration::minutes(5));
    home.give_up(AWAY, &lease, later);

    // Nor does a peer get at the lease of a member.
    let theirs = home.lease(&home.members[2], later).unwrap();
    let request = signed(later);
    let taken = home
        .broker
        .release_lease(AWAY, &theirs.lease_id, &request, later);
    assert_eq!(taken.unwrap_err().to_string(), "unknown lease");
}

#[test]
fn a_lease_that_lapses_frees_the_shard() {
    let home = guild(3);
    home.submit(&manifest("job", 1));
    let lease = home.lend(&bob(), t0()).unwrap();
    assert!(home.lease(&home.members[0], t0()).is_none());
    let later = lease.expires_at;
    let next = home.lease(&home.members[0], later).unwrap();
    assert_eq!(next.shard_index, lease.shard_index);
    assert_eq!(home.reserved(), 3.0, "only for the second one");
}

#[test]
fn a_copy_of_a_request_takes_no_second_lease() {
    let home = guild(3);
    home.submit(&manifest("job", 3));
    let ask = signed(t0());
    let send = || {
        let lease = home
            .broker
            .request_lease_for_peer(&bob().identity, &ask, &offer(), t0());
        lease.map(|lease| lease.unwrap().lease_id)
    };
    // Whichever comes first, the worker learns of the one lease.
    let first = send().unwrap();
    assert_eq!(send().unwrap(), first);
    assert_eq!(home.read::<u32>("SELECT COUNT(*) FROM leases"), 1);
    assert_ne!(home.lend(&bob(), t0()).unwrap().lease_id, first);

    // A copy of a request that was refused does not succeed later.
    let home = guild_with(3, |config| config.peers[0].max_open_shards = 1);
    home.submit(&manifest("job", 3));
    let lease = home.lend(&bob(), t0()).unwrap();
    let ask = signed(t0());
    let send = || {
        home.broker
            .request_lease_for_peer(&bob().identity, &ask, &offer(), t0())
    };
    assert_eq!(refusal(send()), "too many open shards");
    home.give_up(AWAY, &lease, t0());
    assert!(refusal(send()).contains("came first"));
    assert!(home.lend(&bob(), t0()).is_some());
}

#[test]
fn a_new_domain_does_not_turn_members_into_strangers() {
    // The IDs of members keep the old name. They still are no peers.
    let home = guild(4);
    home.submit(&manifest("job", 1));
    home.write(&home.members[0]);
    let mut config = home.config.clone();
    drop(home.broker);
    config.domain = "guild.moved.example".to_string();
    let broker = open(&config);
    let ask = |member: &Node| {
        let request = signed(t0());
        broker.request_lease(&member.id(), &request, &offer(), t0())
    };
    let lease = ask(&home.members[1]).unwrap().unwrap();
    let db = Connection::open(home.dir.path().join("data/guild.db")).unwrap();
    let (holder, key): (String, Option<String>) = db
        .query_row(
            "SELECT holder, worker_key FROM leases WHERE id = ?1",
            [&lease.lease_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((holder, key), (home.members[1].id(), None));
}
