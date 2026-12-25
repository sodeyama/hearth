//! Workers and requesters talking to a broker over real sockets.

mod hub;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use chrono::Utc;
use hearth_client::api::{JobStatus, Lease, LeaseRequest, PublicationClaim};
use hearth_client::auth::sha256_hex;
use hearth_client::{Client, ClientError, Credentials};
use hearth_core::{EscrowStatus, Score, SecretKey, ShardOutput};
use hearth_daemon::{
    Broker, BrokerPolicy, DRY_RUN_RUNTIME, DryRunner, GuildConfig, PublicationChecker, Runner,
    RunnerError, Running, ShardScores, Worker, WorkerConfig, serve,
};
use hub::Hub;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const GUILD: &str = "guild.test.example";

struct Guild {
    dir: TempDir,
    broker: Arc<Broker>,
    /// Where members publish.
    hub: Hub,
    address: SocketAddr,
    stop: CancellationToken,
}

impl Drop for Guild {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Guild {
    /// Start a broker that audits every shard or none.
    async fn start(audit: bool, policy: BrokerPolicy) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = GuildConfig {
            domain: GUILD.to_string(),
            listen: ([127, 0, 0, 1], 0).into(),
            data_dir: dir.path().to_path_buf(),
            approved_runtimes: vec![DRY_RUN_RUNTIME.to_string()],
            policy,
            peers: vec![],
        };
        let roll = if audit { 0.0 } else { 0.999 };
        let hub = Hub::default();
        let url = hub.start().await;
        let checker = PublicationChecker::with_hosts(&url, &url, &url).unwrap();
        let broker = Broker::with_dice(config, move || Ok(roll)).unwrap();
        let broker = Arc::new(broker.with_publications(checker));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let stopped = stop.clone().cancelled_owned();
        tokio::spawn(serve(Arc::clone(&broker), listener, stopped));
        Self {
            dir,
            broker,
            hub,
            address,
            stop,
        }
    }

    /// Register a member and connect as them.
    fn join(&self, name: &str, seed: u8) -> Client {
        let key = SecretKey::from_seed([seed; 32]);
        let credentials = Credentials::new(&format!("github:{name}"), GUILD, key);
        self.broker
            .add_member(credentials.identity.clone(), Utc::now())
            .unwrap();
        Client::new(&format!("http://{}", self.address), credentials).unwrap()
    }
}

fn manifest(items: u32) -> String {
    include_str!("../../../examples/dry-run.hearth.toml")
        .replace("github:sodeyama", "github:alice")
        .replace("guild.tokyo-oss-lab.example", GUILD)
        .replace("dataset_items = 1319", &format!("dataset_items = {items}"))
        .replace("shard_size = 330", "shard_size = 2")
        // At 1.0 every shard is audited, whatever the dice say.
        .replace("spot_check_rate = 1.0", "spot_check_rate = 0.5")
}

async fn drain(worker: Worker) {
    let never = CancellationToken::new();
    let run = worker.run(&never, true);
    let finished = tokio::time::timeout(Duration::from_secs(20), run).await;
    finished.expect("the worker should run dry").unwrap();
}

fn honest(client: &Client) -> Worker {
    Worker::with_runner(client.clone(), DRY_RUN_RUNTIME, Box::new(DryRunner))
}

/// A runner built from a closure.
struct Custom<F>(F);

impl<F> Runner for Custom<F>
where
    F: Fn(&Lease) -> Result<ShardOutput, RunnerError> + Send + Sync,
{
    fn run<'a>(&'a self, lease: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(async move { (self.0)(lease) })
    }

    fn score<'a>(&'a self, _: &'a Lease, _: &'a [u8]) -> Running<'a, ShardScores> {
        unimplemented!("no job here is audited by likelihood")
    }
}

/// Writes this for every shard of two items, and gives fixed scores to it.
const TEXT: &str = concat!(
    r#"{"item":0,"rollout":0,"text":"one","finish_reason":"stop"}"#,
    "\n",
    r#"{"item":1,"rollout":0,"text":"two","finish_reason":"stop"}"#,
    "\n",
);

struct Model {
    /// Set when it is asked to score any other text.
    surprised: Arc<AtomicBool>,
}

impl Runner for Model {
    fn run<'a>(&'a self, _: &'a Lease) -> Running<'a, ShardOutput> {
        Box::pin(async { Ok(output(TEXT)) })
    }

    fn score<'a>(&'a self, _: &'a Lease, output: &'a [u8]) -> Running<'a, ShardScores> {
        if output != TEXT.as_bytes() {
            self.surprised.store(true, Ordering::SeqCst);
        }
        Box::pin(async {
            Ok(ShardScores {
                metrics: BTreeMap::new(),
                scores: vec![Score::from([-3.5, 0.0]), Score::from([0.25, 1.5])],
            })
        })
    }
}

fn output(text: &str) -> ShardOutput {
    ShardOutput {
        bytes: text.as_bytes().to_vec(),
        metrics: BTreeMap::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guild_catches_a_cheat_and_publishes_an_artifact() {
    let guild = Guild::start(true, BrokerPolicy::default()).await;
    let alice = guild.join("alice", 1);
    let clients = [("cheat", 2), ("bob", 3), ("carol", 4)].map(|(n, s)| guild.join(n, s));
    let [cheat, bob, carol] = &clients;
    let job = alice.submit_job(manifest(5)).await.unwrap();
    assert_eq!(job.shards.total, 3);

    // The cheat goes first and forges everything it can get.
    let forge = Custom(|_: &Lease| Ok(output("forged\n")));
    drain(Worker::with_runner(
        cheat.clone(),
        DRY_RUN_RUNTIME,
        Box::new(forge),
    ))
    .await;
    drain(honest(bob)).await;
    drain(honest(carol)).await;

    guild.broker.tick(Utc::now()).unwrap();
    let job = alice.job(&job.job_id).await.unwrap();
    assert_eq!((job.shards.verified, job.shards.audited), (3, 3));

    let artifact = alice.artifact(&job.job_id).await.unwrap();
    let artifact = artifact.bytes().await.unwrap();
    assert_eq!(artifact.iter().filter(|&&byte| byte == b'\n').count(), 5);
    assert!(artifact.starts_with(b"{\"item\":0,"));
    assert_eq!(job.artifact_sha256, Some(sha256_hex(&artifact)));

    // Reported before it is public, then reported again.
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let claim = PublicationClaim {
        revision: commit.to_string(),
        path: "artifact.jsonl".to_string(),
        sha256: sha256_hex(&artifact),
    };
    let checked = async || {
        alice.claim_publication(&job.job_id, &claim).await.unwrap();
        loop {
            let escrow = alice.job(&job.job_id).await.unwrap().escrow;
            if escrow.status != EscrowStatus::Locked || escrow.problem.is_some() {
                return escrow;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let escrow = checked().await;
    assert_eq!(escrow.status, EscrowStatus::Locked);
    assert!(escrow.problem.unwrap().contains("is not public (404"));

    let repo = "datasets/sodeyama/hearth-dry-run";
    let about =
        r#"{"private":false,"gated":false,"disabled":false,"cardData":{"license":"cc0-1.0"}}"#;
    let hub = &guild.hub;
    hub.put(&format!("/api/{repo}/revision/{commit}"), about.as_bytes());
    let commits = format!(r#"[{{"id":"{commit}"}}]"#);
    hub.put(&format!("/api/{repo}/commits/main"), commits.as_bytes());
    let file = format!("/{repo}/resolve/{commit}/artifact.jsonl");
    hub.put(&file, &artifact);
    assert_eq!(checked().await.status, EscrowStatus::Settled);

    let price = 0.5;
    let cheat = cheat.member_status().await.unwrap();
    assert_eq!(cheat.balance_ncu, 0.0);
    assert_eq!(cheat.open_cases, 3);
    for worker in [bob, carol] {
        let status = worker.member_status().await.unwrap();
        assert!(
            (status.balance_ncu - 3.0 * price).abs() < 1e-3,
            "{status:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_score_the_text_of_each_other() {
    let guild = Guild::start(true, BrokerPolicy::default()).await;
    let alice = guild.join("alice", 1);
    let clients = [("bob", 2), ("carol", 3)].map(|(name, seed)| guild.join(name, seed));
    let [bob, carol] = &clients;
    let surprised = Arc::new(AtomicBool::new(false));
    let work = async |client: &Client| {
        let model = Model {
            surprised: Arc::clone(&surprised),
        };
        let runner = Box::new(model);
        drain(Worker::with_runner(client.clone(), DRY_RUN_RUNTIME, runner)).await;
    };

    let by_likelihood = manifest(2) + "audit = \"likelihood\"\n";
    let job = alice.submit_job(by_likelihood.clone()).await.unwrap();
    work(bob).await;
    work(carol).await;
    work(bob).await;
    assert!(!surprised.load(Ordering::SeqCst));
    let shards = alice.job(&job.job_id).await.unwrap().shards;
    assert_eq!((shards.verified, shards.audited), (1, 1));
    for (worker, earned) in [(bob, 1.0), (carol, 0.5)] {
        let balance = worker.member_status().await.unwrap().balance_ncu;
        assert!((balance - earned).abs() < 1e-3, "{balance}");
    }

    // A text that is not the one in the lease is not even given to the model.
    let again = by_likelihood.replace("name = \"", "name = \"again-");
    let job = alice.submit_job(again).await.unwrap();
    work(bob).await;
    let stored = guild.dir.path().join("outputs");
    let stored = stored.join(sha256_hex(TEXT.as_bytes()));
    std::fs::write(stored, TEXT.replace("two", "2")).unwrap();
    work(carol).await;
    assert!(!surprised.load(Ordering::SeqCst));
    assert_eq!(alice.job(&job.job_id).await.unwrap().shards.open, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_runner_returns_its_shard() {
    let guild = Guild::start(false, BrokerPolicy::default()).await;
    let alice = guild.join("alice", 1);
    let bob = guild.join("bob", 2);
    let job = alice.submit_job(manifest(2)).await.unwrap();

    let failures = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&failures);
    let flaky = Custom(move |_: &Lease| {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(RunnerError("out of memory".to_string()))
        } else {
            Ok(output("second try\n"))
        }
    });
    drain(Worker::with_runner(bob, DRY_RUN_RUNTIME, Box::new(flaky))).await;
    assert_eq!(failures.load(Ordering::SeqCst), 2);
    assert_eq!(alice.job(&job.job_id).await.unwrap().shards.verified, 1);
}

/// Never finishes, and records when it is dropped.
struct Endless(Arc<AtomicBool>);

struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Runner for Endless {
    fn run<'a>(&'a self, _: &'a Lease) -> Running<'a, ShardOutput> {
        let guard = SetOnDrop(Arc::clone(&self.0));
        Box::pin(async move {
            let _guard = guard;
            std::future::pending().await
        })
    }

    fn score<'a>(&'a self, _: &'a Lease, _: &'a [u8]) -> Running<'a, ShardScores> {
        unimplemented!("no job here is audited by likelihood")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_shard_keeps_its_lease_and_shutdown_gives_it_back() {
    let policy = BrokerPolicy {
        lease_secs: 1,
        ..BrokerPolicy::default()
    };
    let guild = Guild::start(false, policy).await;
    let alice = guild.join("alice", 1);
    let bob = guild.join("bob", 2);
    let carol = guild.join("carol", 3);
    alice.submit_job(manifest(2)).await.unwrap();

    let stopped = Arc::new(AtomicBool::new(false));
    let runner = Box::new(Endless(Arc::clone(&stopped)));
    let worker = Worker::with_runner(bob, DRY_RUN_RUNTIME, runner);
    let shutdown = CancellationToken::new();
    let signal = shutdown.clone();
    let running = tokio::spawn(async move { worker.run(&signal, false).await });

    // Well past the original expiry, the shard is still taken.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let offer = LeaseRequest {
        runtimes: vec![DRY_RUN_RUNTIME.to_string()],
        vram_gb: 1,
        primitives: vec![],
    };
    assert!(carol.request_lease(&offer).await.unwrap().is_none());
    assert!(!stopped.load(Ordering::SeqCst));

    shutdown.cancel();
    let stopping = tokio::time::timeout(Duration::from_secs(5), running).await;
    let result = stopping.expect("shutdown must interrupt a running shard");
    result.unwrap().unwrap();
    assert!(stopped.load(Ordering::SeqCst));
    assert!(carol.request_lease(&offer).await.unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_never_runs_a_runtime_it_did_not_offer() {
    let guild = Guild::start(false, BrokerPolicy::default()).await;
    let alice = guild.join("alice", 1);
    let bob = guild.join("bob", 2);
    let job: JobStatus = alice.submit_job(manifest(2)).await.unwrap();

    let ran = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&ran);
    let runner = Custom(move |_: &Lease| {
        flag.store(true, Ordering::SeqCst);
        Ok(output("x"))
    });
    drain(Worker::with_runner(bob, "other@sha256:x", Box::new(runner))).await;
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(alice.job(&job.job_id).await.unwrap().shards.open, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_is_turned_away() {
    let guild = Guild::start(false, BrokerPolicy::default()).await;
    let key = SecretKey::from_seed([9; 32]);
    let eve = Credentials::new("github:eve", GUILD, key);
    let eve = Client::new(&format!("http://{}", guild.address), eve).unwrap();
    let worker = honest(&eve);
    let never = CancellationToken::new();
    let run = worker.run(&never, false);
    let result = tokio::time::timeout(Duration::from_secs(5), run).await;
    let err = result.expect("must not retry forever").unwrap_err();
    assert!(err.to_string().contains("not a member"), "{err}");
}

#[tokio::test]
async fn a_signed_request_does_not_follow_redirects() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&connections);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = stream.read(&mut [0; 4096]).await;
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{address}/elsewhere\r\n\
                 content-length: 0\r\nconnection: close\r\n\r\n"
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });

    let key = SecretKey::from_seed([1; 32]);
    let credentials = Credentials::new("github:alice", GUILD, key);
    let client = Client::new(&format!("http://{address}"), credentials).unwrap();
    let err = client.member_status().await.unwrap_err();
    assert!(matches!(err, ClientError::Refused { status, .. } if status == 307));
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_download_has_an_end() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.read(&mut [0; 4096]).await;
        let start = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
        stream.write_all(start).await.unwrap();
        while stream.write_all(&[0; 65_536]).await.is_ok() {}
    });

    let credentials = Credentials::new("github:bob", GUILD, SecretKey::from_seed([1; 32]));
    let client = Client::new(&format!("http://{address}"), credentials).unwrap();
    let download = client.output_to_score("lease");
    let result = tokio::time::timeout(Duration::from_secs(20), download).await;
    let err = result.expect("must not read forever").unwrap_err();
    assert!(matches!(err, ClientError::TooLarge(_)), "{err}");
    assert!(!err.is_transient());
}

#[test]
fn placeholder_output_cannot_pass_for_a_real_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let key = SecretKey::from_seed([1; 32]);
    Credentials::new("github:bob", GUILD, key)
        .create(&dir.path().join("worker.key"))
        .unwrap();
    let path = dir.path().join("worker.toml");
    let example = include_str!("../../../examples/worker.toml");

    std::fs::write(&path, example).unwrap();
    assert!(Worker::from_config(&WorkerConfig::load(&path).unwrap()).is_ok());

    let real = format!("ghcr.io/lab/vllm@sha256:{}", "a".repeat(64));
    std::fs::write(&path, example.replace(DRY_RUN_RUNTIME, &real)).unwrap();
    let Err(err) = Worker::from_config(&WorkerConfig::load(&path).unwrap()) else {
        panic!("the dry-run runner must not serve {real}");
    };
    assert!(err.to_string().contains("only serves"), "{err}");
}
