//! What two Guilds tell each other, and what they do not believe (RFC-0008).

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Path;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use hearth_client::api::{ErrorBody, JobStatus, LeaseRequest, SignedManifest, SubmitJob};
use hearth_client::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, answer_payload, job_id, manifest_payload,
    request_payload,
};
use hearth_client::{ClientError, PeerClient, create_broker_key};
use hearth_core::{Identity, SecretKey, verify_signature};
use hearth_daemon::{
    Broker, GuildConfig, PeerBroker, PeerError, SignedRequest, broker_key,
    create_missing_broker_key, router,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

const HOME: &str = "guild.home.example";
const AWAY: &str = "guild.away.example";
const RUNTIME: &str =
    "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";

fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

/// A directory with the configuration of a Guild, and what follows it.
fn guild_file_of(domain: &str, peers: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guild.toml");
    let text = format!(
        "domain = \"{domain}\"\ndata_dir = \"data\"\napproved_runtimes = [\"{RUNTIME}\"]\n{peers}\n"
    );
    std::fs::write(&path, text).unwrap();
    (dir, path)
}

fn guild_file(peers: &str) -> (TempDir, PathBuf) {
    guild_file_of(HOME, peers)
}

fn peer(domain: &str, public_key: &str, more: &str) -> String {
    format!("[[peers]]\ndomain = \"{domain}\"\npublic_key = \"{public_key}\"\n{more}\n")
}

/// Why a configuration is refused. Empty if it is not.
fn refusal(peers: &str) -> String {
    let (_dir, path) = guild_file(peers);
    GuildConfig::load(&path).map_or_else(|err| err.to_string(), |_| String::new())
}

#[test]
fn every_peer_has_a_domain_and_a_key_of_its_own() {
    let [one, two] = [1, 2].map(|seed| key(seed).public_key());
    let shouted = one.to_uppercase().replace("ED25519", "ed25519");
    let away = peer(AWAY, &one, "");
    let other = "guild.other.example";
    assert_eq!(refusal(&away), "");
    assert_eq!(refusal(&format!("{away}{}", peer(other, &two, ""))), "");

    for (peers, reason) in [
        (peer(HOME, &one, ""), "this Guild itself"),
        (format!("{away}{}", peer(AWAY, &two, "")), "listed twice"),
        (format!("{away}{}", peer(other, &one, "")), "the same key"),
        // Neither may look like the other in a different spelling.
        (peer("Guild.away.example", &one, ""), "lowercase"),
        (peer("guild.away.example.", &one, ""), "not a domain"),
        (peer(AWAY, &shouted, ""), "malformed key"),
        // The ID of a member would let its owner speak for a Guild.
        (
            peer("github:bob@guild.away.example", &one, ""),
            "not a domain",
        ),
        (peer(AWAY, "ed25519:00", ""), "malformed key"),
        // A configured limit opts in, so the peer needs an address.
        (
            peer(AWAY, &one, "credit_limit_ncu = 5.0"),
            "credit_limit_ncu",
        ),
        (peer(AWAY, &one, "primitives = []"), "primitives"),
        (peer(AWAY, &one, "primitives = [\"other\"]"), "other"),
        (peer(AWAY, &one, "credit_limit = 0.0"), "credit_limit"),
    ] {
        let found = refusal(&peers);
        assert!(found.contains(reason), "{peers}: {found}");
    }
}

/// A request to the broker that is not a copy of one with another name.
fn request(name: &str, signed_at: chrono::DateTime<Utc>) -> SignedRequest {
    SignedRequest {
        sha256: name.to_string(),
        signed_at,
    }
}

#[test]
fn a_configured_limit_must_be_valid_even_during_closing() {
    for value in ["-1.0", "nan", "inf", "-inf", "0.0", "1.0"] {
        let more =
            format!("broker = \"https://example.org\"\nclosing = true\ncredit_limit_ncu = {value}");
        let problem = refusal(&peer(AWAY, &key(1).public_key(), &more));
        assert_eq!(
            problem.is_empty(),
            matches!(value, "0.0" | "1.0"),
            "{value}: {problem}"
        );
    }
}

#[test]
fn the_example_of_a_peer_works_once_it_has_a_key() {
    let example = include_str!("../../../examples/guild.toml");
    let (before, after) = example.split_once("# [[peers]]").unwrap();
    let (entry, rest) = after.split_once("\n\n").unwrap();
    let entry = entry.replace("\n# ", "\n").replace(
        "ed25519:<64 hex digits from their operator>",
        &key(1).public_key(),
    );
    let (_dir, path) = guild_file("");
    std::fs::write(&path, format!("{before}[[peers]]{entry}\n\n{rest}")).unwrap();
    let config = GuildConfig::load(&path).unwrap();
    assert_eq!(config.peers.len(), 1);
    assert!(config.peers[0].broker.is_some());
}

#[test]
fn the_url_of_a_broker_has_nothing_that_a_signature_would_miss() {
    let refused = |url: &str| {
        let broker = format!("broker = \"{url}\"");
        refusal(&peer(AWAY, &key(1).public_key(), &broker)).contains("broker must be a URL")
    };
    for good in [
        "https://hearth.away.example",
        "http://10.0.0.7:7717/hearth/",
    ] {
        assert!(!refused(good), "{good}");
    }
    for bad in [
        "hearth.away.example",
        "file:///etc/passwd",
        "https://user@hearth.away.example",
        "https://:secret@hearth.away.example",
        "https://hearth.away.example/?to=",
        "https://hearth.away.example/#",
    ] {
        assert!(refused(bad), "{bad}");
    }
}

#[cfg(unix)]
#[test]
fn first_use_keeps_guild_state_private_and_existing_modes_intact() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let (dir, path) = guild_file("");
    let mut config = GuildConfig::load(&path).unwrap();
    let data = dir.path().join("new").join("data");
    config.data_dir = data.clone();
    drop(Broker::open(config).unwrap());
    let other = dir.path().join("key-first");
    create_missing_broker_key(&other).unwrap();
    for p in [data.parent().unwrap(), &data, &other] {
        assert_eq!(fs::metadata(p).unwrap().permissions().mode() & 0o077, 0);
    }

    let shared = dir.path().join("existing");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o750)).unwrap();
    let mut existing = GuildConfig::load(&path).unwrap();
    existing.data_dir = shared.clone();
    create_missing_broker_key(&shared).unwrap();
    drop(Broker::open(existing).unwrap());
    assert_eq!(
        fs::metadata(shared).unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn a_broker_keeps_its_key_and_does_not_peer_with_itself() {
    let (dir, path) = guild_file("");
    let data = dir.path().join("data");
    // A Guild without peers needs no key.
    drop(Broker::open(GuildConfig::load(&path).unwrap()).unwrap());
    assert!(!data.join("broker.key").exists());

    let open = |public_key: &str| {
        let mut config = GuildConfig::load(&path).unwrap();
        config.peers = toml::from_str::<GuildConfig>(&format!(
            "domain = \"{HOME}\"\ndata_dir = \"\"\napproved_runtimes = []\n{}",
            peer(AWAY, public_key, "")
        ))
        .unwrap()
        .peers;
        Broker::open(config)
            .map(drop)
            .map_err(|err| err.to_string())
    };
    // Without a key, nothing but the command for it creates one. The old one may be lost.
    let refused = open(&key(1).public_key()).unwrap_err();
    assert!(refused.contains("hearthd peer key"), "{refused}");
    assert!(broker_key(&data).is_err());
    let own = create_missing_broker_key(&data).unwrap().public_key();
    assert_eq!(broker_key(&data).unwrap().public_key(), own);
    let again = create_missing_broker_key(&data).unwrap();
    assert_eq!(again.public_key(), own);

    assert_eq!(open(&key(1).public_key()), Ok(()));
    let refused = open(&own).unwrap_err();
    assert!(refused.contains("our own broker"), "{refused}");
    assert_eq!(broker_key(&data).unwrap().public_key(), own);

    // A damaged key is the operator's to restore. A new one would be a stranger.
    std::fs::write(data.join("broker.key"), "").unwrap();
    assert!(create_missing_broker_key(&data).is_err());
    assert!(open(&key(1).public_key()).is_err());
}

/// Key of the broker of `AWAY`.
fn away_key() -> SecretKey {
    key(100)
}

fn home_key() -> SecretKey {
    key(101)
}

/// Give the Guild in `dir` this key for its broker.
fn keep_key(dir: &TempDir, key: &SecretKey) {
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    create_broker_key(&data.join("broker.key"), key).unwrap();
}

fn alice() -> Identity {
    Identity::new("github:alice", HOME, key(1).public_key())
}

/// A manifest of Alice.
fn manifest(name: &str, peers: bool) -> String {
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
primitive = "eval.shard"
runtimes = ["{RUNTIME}"]
model_uri = "hf://org/model"
model_revision = "a09a35458c702b33eeacc393d103063234e8bc28"
dataset_uri = "hf://org/data"
dataset_sha256 = "{digest}"
dataset_items = 4
[scheduling]
shard_size = 1
min_vram_gb = 16
ncu_per_shard = 1.0
spot_check_rate = 0.5
audit = "likelihood"
peers = {peers}
"#,
        digest = "3".repeat(64),
    )
}

/// The Guild `HOME` with its member Alice, which knows `AWAY`.
struct Home {
    _dir: TempDir,
    broker: Arc<Broker>,
    router: Router,
}

fn home() -> Home {
    let (dir, path) = guild_file(&peer(AWAY, &away_key().public_key(), ""));
    keep_key(&dir, &home_key());
    let broker = Arc::new(Broker::open(GuildConfig::load(&path).unwrap()).unwrap());
    broker.add_member(alice(), Utc::now()).unwrap();
    Home {
        _dir: dir,
        router: router(Arc::clone(&broker)),
        broker,
    }
}

/// A request without a body.
struct Call<'a> {
    guild: &'a str,
    caller: &'a str,
    key: SecretKey,
    age_ms: i64,
}

impl Call<'_> {
    /// The broker of `AWAY` calls `HOME`.
    fn peer() -> Self {
        Call {
            guild: HOME,
            caller: AWAY,
            key: away_key(),
            age_ms: 0,
        }
    }

    fn alice() -> Self {
        Call {
            caller: "github:alice@guild.home.example",
            key: key(1),
            ..Self::peer()
        }
    }

    fn build(&self, method: &str, target: &str) -> Request<Body> {
        let time = Utc::now().timestamp_millis() - self.age_ms;
        let payload = request_payload(self.guild, self.caller, method, target, time, b"");
        Request::builder()
            .method(method)
            .uri(target)
            .header(MEMBER_HEADER, self.caller)
            .header(TIMESTAMP_HEADER, time)
            .header(SIGNATURE_HEADER, self.key.sign(&payload))
            .body(Body::empty())
            .unwrap()
    }
}

impl Home {
    fn submit(&self, manifest: &str) -> String {
        let payload = manifest_payload(HOME, manifest);
        let request = SubmitJob {
            manifest: manifest.to_string(),
            signature: key(1).sign(&payload),
        };
        let job = self.broker.submit_job(&alice(), &request, &[], Utc::now());
        job.unwrap().job_id
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Vec<u8>) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, body.to_vec())
    }

    async fn get<T: DeserializeOwned>(&self, call: &Call<'_>, target: &str) -> T {
        let (status, body) = self.send(call.build("GET", target)).await;
        assert_eq!(status, StatusCode::OK, "{target}");
        serde_json::from_slice(&body).unwrap()
    }
}

#[tokio::test]
async fn a_peer_sees_only_the_jobs_that_are_open_to_others() {
    let home = home();
    let text = manifest("shared", true);
    let shared = home.submit(&text);
    let private = home.submit(&manifest("private", false));

    let listed = async |call: Call<'_>| {
        let jobs: Vec<JobStatus> = home.get(&call, "/v1/jobs").await;
        jobs.into_iter().map(|job| job.job_id).collect::<Vec<_>>()
    };
    assert_eq!(listed(Call::peer()).await, [shared.as_str()]);
    assert_eq!(listed(Call::alice()).await.len(), 2);

    for more in ["", "/manifest"] {
        let of = |job: &str| format!("/v1/jobs/{job}{more}");
        let (status, _) = home.send(Call::peer().build("GET", &of(&shared))).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = home.send(Call::alice().build("GET", &of(&private))).await;
        assert_eq!(status, StatusCode::OK);
        // The answer does not tell whether a job exists that stays at home.
        let hidden = home.send(Call::peer().build("GET", &of(&private))).await;
        let unknown = home.send(Call::peer().build("GET", &of("nope"))).await;
        assert_eq!(hidden.0, StatusCode::NOT_FOUND);
        assert_eq!(hidden, unknown);
    }

    // The peer can check who asked for what without believing the broker.
    let target = format!("/v1/jobs/{shared}/manifest");
    let signed: SignedManifest = home.get(&Call::peer(), &target).await;
    assert_eq!(signed.manifest, text);
    assert_eq!(signed.requester, alice());
    let payload = manifest_payload(HOME, &signed.manifest);
    verify_signature(&signed.requester.public_key, &payload, &signed.signature).unwrap();
    assert_eq!(job_id(HOME, &alice().canonical_id(), &text), shared);

    // A job that is over is no longer listed, but others may have worked for it.
    let requester = alice().canonical_id();
    let now = Utc::now();
    home.broker
        .cancel_job(&requester, &shared, &request("cancel", now), now)
        .unwrap();
    home.broker.tick(Utc::now()).unwrap();
    assert!(listed(Call::peer()).await.is_empty());
    let status: JobStatus = home.get(&Call::peer(), &format!("/v1/jobs/{shared}")).await;
    assert!(status.closed_at.is_some());
}

/// Opening a job costs next to nothing if it is small enough.
#[test]
fn nobody_can_hide_the_jobs_of_others_from_a_peer() {
    let home = home();
    let bob = Identity::new("github:bob", HOME, key(2).public_key());
    home.broker.add_member(bob.clone(), Utc::now()).unwrap();
    let start = Utc::now();
    let submit = |requester: &Identity, key: &SecretKey, name: &str, second: i64| {
        let manifest = manifest(name, true)
            .replace("github:alice", &requester.handle)
            .replace("shard_size = 1", "shard_size = 4")
            .replace("ncu_per_shard = 1.0", "ncu_per_shard = 0.01");
        let request = SubmitJob {
            signature: key.sign(&manifest_payload(HOME, &manifest)),
            manifest,
        };
        let now = start + chrono::Duration::seconds(second);
        let job = home.broker.submit_job(requester, &request, &[], now);
        job.unwrap().job_id
    };
    let flood: Vec<_> = (0..1_010)
        .map(|i| submit(&bob, &key(2), &format!("flood {i}"), i))
        .collect();
    // Only Bob has jobs so far, so Alice works on one of them.
    let offer = LeaseRequest {
        runtimes: vec![RUNTIME.to_string()],
        vram_gb: 24,
        primitives: vec![],
    };
    let worker = alice().canonical_id();
    let ask = request("lease", start);
    let lease = home.broker.request_lease(&worker, &ask, &offer, start);
    let lease = lease.unwrap();
    let leased = lease.unwrap().job_id;
    let late = submit(&alice(), &key(1), "late", 2_000);
    let later = submit(&alice(), &key(1), "later", 2_001);

    let listed = || -> Vec<_> {
        let jobs = home.broker.shared_jobs().unwrap();
        jobs.into_iter().map(|job| job.job_id).collect()
    };
    let expected = [&flood[0], &late, &flood[1], &later, &flood[2], &flood[3]];
    assert!(listed().iter().take(6).eq(expected));
    assert_eq!(listed().len(), 1_000);
    // Nobody else is needed for a cancelled job, even while a worker still has a shard.
    assert!(listed().contains(&leased));
    let requester = bob.canonical_id();
    let cancel = request("cancel", start);
    let status = home.broker.cancel_job(&requester, &leased, &cancel, start);
    let status = status.unwrap();
    assert_eq!(status.closed_at, None);
    assert!(!listed().contains(&leased));
    assert_eq!(listed().len(), 1_000);
}

#[tokio::test]
async fn a_peer_cannot_act_as_a_requester_or_read_member_data() {
    let home = home();
    let job = home.submit(&manifest("shared", true));
    for (method, target) in [
        ("GET", "/v1/members/me".to_string()),
        ("POST", "/v1/jobs".to_string()),
        ("POST", format!("/v1/jobs/{job}/cancel")),
        ("GET", format!("/v1/jobs/{job}/artifact")),
        ("POST", format!("/v1/jobs/{job}/publication")),
    ] {
        let (status, _) = home.send(Call::peer().build(method, &target)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {target}");
        // The route exists, and a member gets past this check.
        let (status, _) = home.send(Call::alice().build(method, &target)).await;
        let past = ![StatusCode::UNAUTHORIZED, StatusCode::METHOD_NOT_ALLOWED].contains(&status);
        assert!(past, "{method} {target}: {status}");
    }
}

#[tokio::test]
async fn nobody_can_speak_for_a_peer() {
    let home = home();
    let send = async |call: Call<'_>| home.send(call.build("GET", "/v1/jobs")).await.0;
    assert_eq!(send(Call::peer()).await, StatusCode::OK);
    let peer = Call::peer;
    for (call, who) in [
        (
            Call {
                key: key(9),
                ..peer()
            },
            "a stranger",
        ),
        (
            Call {
                key: key(1),
                ..peer()
            },
            "a member",
        ),
        (
            Call {
                guild: "guild.other.example",
                ..peer()
            },
            "another broker that was called",
        ),
        (
            Call {
                age_ms: 61_000,
                ..peer()
            },
            "someone who recorded a call",
        ),
        (
            Call {
                caller: "guild.other.example",
                ..peer()
            },
            "a Guild that nobody added",
        ),
        (
            Call {
                caller: HOME,
                ..peer()
            },
            "a peer that claims to be this Guild",
        ),
        (
            Call {
                key: away_key(),
                ..Call::alice()
            },
            "a peer that claims to be a member",
        ),
        (
            Call {
                caller: "github:alice@guild.away.example",
                ..peer()
            },
            "a peer that claims to be one of its members",
        ),
    ] {
        assert_eq!(send(call).await, StatusCode::UNAUTHORIZED, "{who}");
    }
}

/// A signed refusal means that the broker looked at this very request.
#[tokio::test]
async fn a_broker_signs_only_refusals_of_what_a_peer_has_sent() {
    let home = home();
    let private = home.submit(&manifest("private", false));
    let answer = async |request: Request<Body>| {
        let question = request.headers()[SIGNATURE_HEADER].clone();
        let response = home.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        let question = question.to_str().unwrap();
        let payload = answer_payload(question, parts.status.as_u16(), &body);
        let signature = parts.headers.get(SIGNATURE_HEADER);
        let signed = signature.map(|signature| {
            let signature = signature.to_str().unwrap();
            verify_signature(&home_key().public_key(), &payload, signature).unwrap();
        });
        (parts.status, signed.is_some())
    };
    let target = format!("/v1/jobs/{private}");
    let ask = |call: Call<'_>| call.build("GET", &target);
    let refused = answer(ask(Call::peer())).await;
    assert_eq!(refused, (StatusCode::NOT_FOUND, true));

    // Somebody on the way alters a request, and leaves the signature of the peer.
    let mut other_job = ask(Call::peer());
    *other_job.uri_mut() = "/v1/jobs/nope".parse().unwrap();
    let mut other_time = ask(Call::peer());
    let time = Utc::now().timestamp_millis() + 1_000;
    other_time
        .headers_mut()
        .insert(TIMESTAMP_HEADER, time.into());
    let mut longer = ask(Call::peer());
    *longer.body_mut() = Body::from("x");
    // Or holds it back, after a copy of it has arrived.
    let held_back = |age_ms| {
        ask(Call {
            age_ms,
            ..Call::peer()
        })
    };
    for (request, what) in [
        (other_job, "another job"),
        (other_time, "another time"),
        (longer, "a body"),
        (held_back(61_000), "too late"),
        (held_back(-65_000), "too early"),
    ] {
        let (status, signed) = answer(request).await;
        assert!(status.is_client_error() && !signed, "{what}: {status}");
    }
}

/// Serve `app` on a port of its own and return the URL.
async fn listen(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// Answer with `value` like the broker of `HOME`.
fn answer(question: &HeaderMap, value: &impl Serialize) -> (HeaderMap, Vec<u8>) {
    signed_answer(question, 200, value)
}

fn signed_answer(
    question: &HeaderMap,
    status: u16,
    value: &impl Serialize,
) -> (HeaderMap, Vec<u8>) {
    let body = serde_json::to_vec(value).unwrap();
    let question = question[SIGNATURE_HEADER].to_str().unwrap();
    let signature = home_key().sign(&answer_payload(question, status, &body));
    let mut headers = HeaderMap::new();
    headers.insert(SIGNATURE_HEADER, signature.parse().unwrap());
    (headers, body)
}

/// A broker of `HOME` that has these jobs.
fn list_of(jobs: Vec<JobStatus>) -> Router {
    let list = async move |question: HeaderMap| answer(&question, &jobs);
    Router::new().route("/v1/jobs", get(list))
}

/// How `AWAY` talks to the broker of `HOME`.
fn client(url: &str) -> PeerClient {
    let home = home_key().public_key();
    PeerClient::new(url, HOME, &home, AWAY, away_key()).unwrap()
}

/// The configuration of `AWAY`, which knows `HOME` and where its broker is.
fn away(url: &str) -> (TempDir, PathBuf) {
    let broker = format!("broker = \"{url}\"");
    let (dir, path) = guild_file_of(AWAY, &peer(HOME, &home_key().public_key(), &broker));
    keep_key(&dir, &away_key());
    (dir, path)
}

#[tokio::test]
async fn a_guild_finds_the_jobs_that_it_could_work_on() {
    let home = home();
    let shared = home.submit(&manifest("shared", true));
    home.submit(&manifest("private", false));
    let (_dir, path) = away(&listen(home.router.clone()).await);
    let config = GuildConfig::load(&path).unwrap();
    let peer = PeerBroker::new(&config, HOME).unwrap();

    let jobs = peer.open_jobs().await.unwrap();
    assert_eq!(jobs.len(), 1);
    let job = peer.job(&jobs[0].job_id).await.unwrap();
    assert_eq!(job.requester, alice());
    assert_eq!(job.manifest.metadata.name, "shared");
    assert_eq!(job.runtimes, [RUNTIME]);

    let requester = alice().canonical_id();
    let now = Utc::now();
    home.broker
        .cancel_job(&requester, &shared, &request("cancel", now), now)
        .unwrap();
    assert!(peer.open_jobs().await.unwrap().is_empty());

    assert!(PeerBroker::new(&config, "guild.other.example").is_err());
    let (_dir, path) = guild_file(&self::peer(AWAY, &away_key().public_key(), ""));
    let config = GuildConfig::load(&path).unwrap();
    assert!(PeerBroker::new(&config, AWAY).is_err());

    // Another version of the broker may list jobs that need nobody.
    let mut listed = vec![jobs[0].clone(); 5];
    for (i, job) in listed.iter_mut().enumerate().take(4).skip(1) {
        job.job_id = i.to_string().repeat(32);
    }
    listed[1].cancelled = true;
    listed[2].closed_at = Some(Utc::now());
    listed[3].shards.open = 0;
    // The last one is the first again.
    let (_dir, path) = away(&listen(list_of(listed)).await);
    let config = GuildConfig::load(&path).unwrap();
    let peer = PeerBroker::new(&config, HOME).unwrap();
    assert_eq!(peer.open_jobs().await.unwrap(), jobs);
}

/// A broker of `HOME` that answers whatever the test wants.
#[derive(Clone, Default)]
struct Liar {
    says: Arc<Mutex<Option<SignedManifest>>>,
    asked: Arc<AtomicUsize>,
}

impl Liar {
    async fn start(&self) -> String {
        let Self { says, asked } = self.clone();
        let manifest = async move |_: Path<String>, question: HeaderMap| {
            asked.fetch_add(1, Ordering::SeqCst);
            answer(&question, &*says.lock().unwrap())
        };
        listen(Router::new().route("/v1/jobs/{job_id}/manifest", get(manifest))).await
    }
}

fn signed_by(
    requester: Identity,
    key: &SecretKey,
    guild: &str,
    manifest: String,
) -> SignedManifest {
    SignedManifest {
        signature: key.sign(&manifest_payload(guild, &manifest)),
        manifest,
        requester,
    }
}

fn id_of(signed: &SignedManifest) -> String {
    job_id(HOME, &signed.requester.canonical_id(), &signed.manifest)
}

#[tokio::test]
async fn a_guild_does_not_believe_what_a_broker_says_about_a_job() {
    let liar = Liar::default();
    let (_dir, path) = away(&liar.start().await);
    let config = GuildConfig::load(&path).unwrap();
    let peer = PeerBroker::new(&config, HOME).unwrap();
    let ask = async |signed: &SignedManifest, id: &str| {
        *liar.says.lock().unwrap() = Some(signed.clone());
        let job = peer.job(id).await;
        job.map(|job| job.runtimes).map_err(|err| err.to_string())
    };

    let text = manifest("job", true);
    let by_alice = |text: &str| signed_by(alice(), &key(1), HOME, text.to_string());
    let honest = by_alice(&text);
    let runtimes = vec![RUNTIME.to_string()];
    assert_eq!(ask(&honest, &id_of(&honest)).await, Ok(runtimes.clone()));
    // Only one of the runtimes has to be known here.
    let other = RUNTIME.replace('1', "2");
    let two = by_alice(&text.replace(
        &format!("[\"{RUNTIME}\"]"),
        &format!("[\"{other}\", \"{RUNTIME}\"]"),
    ));
    assert_eq!(ask(&two, &id_of(&two)).await, Ok(runtimes));

    let bob = |guild: &str| Identity::new("github:bob", guild, key(2).public_key());
    let lies = [
        (
            SignedManifest {
                manifest: text.replace("ncu_per_shard = 1.0", "ncu_per_shard = 9.0"),
                ..honest.clone()
            },
            "signature",
        ),
        (signed_by(alice(), &key(9), HOME, text.clone()), "signature"),
        // Made for another Guild, where the requester may have paid for it.
        (
            signed_by(alice(), &key(1), "guild.other.example", text.clone()),
            "signature",
        ),
        (
            by_alice(&text.replace(HOME, "guild.other.example")),
            "metadata.guild",
        ),
        (
            signed_by(bob(HOME), &key(2), HOME, text.clone()),
            "metadata.author",
        ),
        // A debt of one of our own members.
        (
            signed_by(
                bob(AWAY),
                &key(2),
                HOME,
                text.replace("github:alice", "github:bob"),
            ),
            "is not a member of",
        ),
        (by_alice(&manifest("job", false)), "did not open"),
        (by_alice(&text.replace("\"MIT\"", "\"secret\"")), "license"),
        (
            by_alice(&text.replace("ncu_per_shard = 1.0", "ncu_per_shard = 10.1")),
            "ncu_per_shard",
        ),
        (
            by_alice(&text.replace(RUNTIME, &other)),
            "none of its runtimes",
        ),
    ];
    for (signed, reason) in lies {
        let refused = ask(&signed, &id_of(&signed)).await.unwrap_err();
        assert!(refused.contains(reason), "{reason}: {refused}");
    }

    // Two manifests under one ID, or an ID that is a path.
    let refused = ask(&by_alice(&manifest("job 2", true)), &id_of(&honest)).await;
    assert!(refused.unwrap_err().contains("another job"));
    let asked = liar.asked.load(Ordering::SeqCst);
    for id in ["", "..", "../../leases", &id_of(&honest).to_uppercase()] {
        let refused = ask(&honest, id).await.unwrap_err();
        assert!(refused.contains("malformed"), "{id}: {refused}");
    }
    assert_eq!(liar.asked.load(Ordering::SeqCst), asked);
}

/// Somebody on the way may read what two brokers say, and answer in the place of one.
#[tokio::test]
async fn only_the_peer_itself_can_answer() {
    let home = home();
    home.submit(&manifest("shared", true));
    let url = listen(home.router.clone()).await;
    assert_eq!(client(&url).jobs().await.unwrap().len(), 1);
    // The operator entered the wrong key.
    let wrong = key(9).public_key();
    let wrong = PeerClient::new(&url, HOME, &wrong, AWAY, away_key()).unwrap();

    let unsigned = Router::new().route("/v1/jobs", get(async || "[]"));
    let altered = async |question: HeaderMap| {
        let (headers, _) = answer(&question, &["something else"]);
        (headers, "[]")
    };
    let altered = Router::new().route("/v1/jobs", get(altered));
    let relabeled = async |question: HeaderMap| {
        let answer = answer(&question, &Vec::<JobStatus>::new());
        (StatusCode::NON_AUTHORITATIVE_INFORMATION, answer)
    };
    let relabeled = Router::new().route("/v1/jobs", get(relabeled));
    // An old list, in which a job was still open.
    let old = Arc::new(Mutex::new(None));
    let replayed = async move |question: HeaderMap| {
        let mut old = old.lock().unwrap();
        old.get_or_insert_with(|| answer(&question, &Vec::<JobStatus>::new()))
            .clone()
    };
    let replayed = client(&listen(Router::new().route("/v1/jobs", get(replayed))).await);
    assert!(replayed.jobs().await.unwrap().is_empty());
    // Requests carry the time in milliseconds, so the next one is another question.
    tokio::time::sleep(Duration::from_millis(5)).await;

    for (client, who) in [
        (wrong, "another key"),
        (client(&listen(unsigned).await), "no signature"),
        (client(&listen(altered).await), "another body"),
        (client(&listen(relabeled).await), "another status"),
        (replayed, "an old answer"),
    ] {
        let err = client.jobs().await.unwrap_err();
        assert!(matches!(err, ClientError::Unproven { .. }), "{who}: {err}");
    }
}

/// A refusal can cost honest work. Whoever cannot prove to be the peer decides nothing,
/// no matter what they answer.
#[tokio::test]
async fn only_the_peer_itself_can_refuse() {
    let no = || ErrorBody {
        error: "no such job".to_string(),
    };
    let id = "0".repeat(32);
    let ask = async |app: Router| {
        let (_dir, path) = away(&listen(app).await);
        let config = GuildConfig::load(&path).unwrap();
        let peer = PeerBroker::new(&config, HOME).unwrap();
        peer.job(&id).await.unwrap_err()
    };
    // The real broker does not have the job. The next one may be there.
    let err = ask(home().router).await;
    assert!(!err.ends_visit(), "{err}");
    let PeerError::Client(ClientError::Refused { status, .. }) = err else {
        panic!("{err}");
    };
    assert_eq!(status, StatusCode::NOT_FOUND);

    let route = "/v1/jobs/{job_id}/manifest";
    // The peer has signed this, but it does not know the answer itself.
    let broken = async move |question: HeaderMap| {
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        (status, signed_answer(&question, 500, &no()))
    };
    let err = ask(Router::new().route(route, get(broken))).await;
    assert!(err.ends_visit(), "{err}");
    let refused = matches!(err, PeerError::Client(ClientError::Refused { .. }));
    assert!(refused, "{err}");

    let unsigned = async move || (StatusCode::NOT_FOUND, Json(no()));
    let altered = async move |question: HeaderMap| {
        let (headers, _) = signed_answer(&question, 404, &no());
        (StatusCode::NOT_FOUND, headers, Json("something else"))
    };
    let relabeled =
        async move |question: HeaderMap| (StatusCode::GONE, signed_answer(&question, 404, &no()));
    // The peer has said this, but about something else.
    let elsewhere = async move |mut question: HeaderMap| {
        question.insert(SIGNATURE_HEADER, "another question".parse().unwrap());
        (StatusCode::NOT_FOUND, signed_answer(&question, 404, &no()))
    };
    let stranger = async move |question: HeaderMap| {
        let body = serde_json::to_vec(&no()).unwrap();
        let question = question[SIGNATURE_HEADER].to_str().unwrap();
        let signature = key(9).sign(&answer_payload(question, 404, &body));
        (StatusCode::NOT_FOUND, [(SIGNATURE_HEADER, signature)], body)
    };
    let endless = async || Body::from_stream(chunks(vec![b' '; 1 << 20], Duration::ZERO));
    for (app, what) in [
        (get(unsigned), "no signature"),
        (get(altered), "another body"),
        (get(relabeled), "another status"),
        (get(elsewhere), "another question"),
        (get(stranger), "another key"),
        (get(async || StatusCode::NO_CONTENT), "success"),
        (get(endless), "too much to check"),
    ] {
        let err = ask(Router::new().route(route, app)).await;
        // Whoever answers here would do so for the next job as well.
        assert!(err.ends_visit(), "{what}: {err}");
        let unproven = matches!(err, PeerError::Client(ClientError::Unproven { .. }));
        assert!(unproven, "{what}: {err}");
    }
}

#[tokio::test]
async fn a_peer_cannot_flood_or_stall_whoever_asks() {
    let endless = || async { Body::from_stream(chunks(vec![b' '; 1 << 20], Duration::ZERO)) };
    let drip = || async { Body::from_stream(chunks(vec![b' '], Duration::from_millis(20))) };
    let refusal = move || async move { (StatusCode::BAD_REQUEST, endless().await) };
    let client = async |app: Router| {
        let client = client(&listen(app).await);
        client.max_time(Duration::from_secs(5))
    };

    let flood = client(Router::new().route("/v1/jobs", get(endless))).await;
    let err = flood.jobs().await.unwrap_err();
    assert!(matches!(err, ClientError::Unproven { .. }), "{err}");
    let chatty = client(Router::new().route("/v1/jobs", get(refusal))).await;
    let err = chatty.jobs().await.unwrap_err();
    assert!(matches!(err, ClientError::Unproven { .. }), "{err}");

    // A reason may end up in a log, so it cannot be as long as a list of jobs.
    for (length, shown) in [(1_000, true), (1 << 20, false)] {
        let error = "x".repeat(length);
        let refusal = async move || (StatusCode::BAD_REQUEST, Json(ErrorBody { error }));
        let talker = client(Router::new().route("/v1/jobs", get(refusal))).await;
        let text = talker.jobs().await.unwrap_err().to_string();
        assert_eq!(text.contains("xxx"), shown);
        assert!(text.len() < 2_000);
    }

    // Never silent for long, so only a limit on the whole answer helps.
    let slow = client(Router::new().route("/v1/jobs", get(drip))).await;
    let start = Instant::now();
    let err = slow.max_time(Duration::from_millis(300)).jobs().await;
    assert!(matches!(err, Err(ClientError::Transport(_))), "{err:?}");
    assert!(start.elapsed() < Duration::from_secs(4));
}

/// Each answer comes quickly, but there is always one more job.
#[tokio::test]
async fn a_visit_ends_even_if_every_answer_is_in_time() {
    let home = home();
    let job = home.submit(&manifest("shared", true));
    let manifest = async move |question: HeaderMap| {
        tokio::time::sleep(Duration::from_millis(20)).await;
        // A valid refusal concerns just one job. A broken answer ends the visit.
        let no = ErrorBody {
            error: "no manifest".into(),
        };
        let (headers, body) = signed_answer(&question, 404, &no);
        (StatusCode::NOT_FOUND, headers, body)
    };
    let app = Router::new().route("/v1/jobs/{job_id}/manifest", get(manifest));
    let (_dir, path) = away(&listen(app).await);
    let config = GuildConfig::load(&path).unwrap();
    let peer = PeerBroker::new(&config, HOME).unwrap();
    let peer = peer.max_visit(Duration::from_millis(400));
    let mut asked = 0;
    let end = loop {
        let err = peer.job(&job).await.unwrap_err();
        if err.ends_visit() {
            break err;
        }
        asked += 1;
        assert!(asked < 100, "the visit goes on");
    };
    assert!(matches!(end, PeerError::TooLong), "{end}");
    assert!(asked > 0);
}

/// The same bytes again and again, with a pause before each.
fn chunks(
    bytes: Vec<u8>,
    pause: Duration,
) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    let bytes = Bytes::from(bytes);
    futures_util::stream::unfold((), move |()| {
        let bytes = bytes.clone();
        async move {
            tokio::time::sleep(pause).await;
            Some((Ok(bytes), ()))
        }
    })
}

#[tokio::test]
async fn the_largest_honest_answers_are_accepted() {
    let home = home();
    // A comment that needs an escape for each character fills the largest request.
    let mut text = manifest("shared", true);
    text.push_str(&format!("# {}\n", "\"".repeat((1 << 20) - 700)));
    let request = SubmitJob {
        signature: key(1).sign(&manifest_payload(HOME, &text)),
        manifest: text.clone(),
    };
    let body = serde_json::to_vec(&request).unwrap();
    let limit = 2 << 20;
    assert!(
        (limit - 1_024..=limit).contains(&body.len()),
        "{}",
        body.len()
    );
    let id = home.submit(&text);

    let client = client(&listen(home.router.clone()).await);
    assert_eq!(client.manifest(&id).await.unwrap().manifest, text);

    // The longest names, in characters that need an escape.
    let longest = manifest("\\\"", true)
        .replace(
            "name = \"\\\"\"",
            &format!("name = \"{}\"", "\\\"".repeat(200)),
        )
        .replace("hf://alice/results", &format!("hf://a/{}", "x".repeat(249)));
    let id = home.submit(&longest);
    let jobs = client.jobs().await.unwrap();
    let job = jobs.into_iter().find(|job| job.job_id == id).unwrap();
    assert_eq!(
        (job.name.len(), job.escrow.publish_target.len()),
        (200, 256)
    );
    let many = vec![job; 1_000];
    let client = self::client(&listen(list_of(many.clone())).await);
    assert_eq!(client.jobs().await.unwrap(), many);
}

/// Run `hearthd peer` and return what it prints, and whether it succeeded.
async fn hearthd_peer(config: &std::path::Path, args: &[&str]) -> (String, bool) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hearthd"));
    command.arg("peer").args(args).arg("--config").arg(config);
    let run = tokio::task::spawn_blocking(move || command.output().unwrap());
    let output = run.await.unwrap();
    let text = [output.stdout, output.stderr].concat();
    (String::from_utf8(text).unwrap(), output.status.success())
}

#[tokio::test]
async fn an_operator_exchanges_keys_and_looks_at_jobs() {
    let (_dir, path) = guild_file("");
    let (created, success) = hearthd_peer(&path, &["key"]).await;
    assert!(success && created.starts_with("ed25519:"), "{created}");
    let public_key = created.lines().next().unwrap();
    let (again, _) = hearthd_peer(&path, &["key"]).await;
    assert_eq!(again, format!("{public_key}\n"));

    let home = home();
    let id = home.submit(&manifest("shared", true));
    let named = manifest("shared", true).replace("\"shared\"", "\"\\u202edone\"");
    home.submit(&named);
    let (_dir, path) = away(&listen(home.router.clone()).await);
    let (text, success) = hearthd_peer(&path, &["jobs", HOME]).await;
    assert!(success, "{text}");
    for part in [
        id.as_str(),
        "open=4/4",
        "github:alice@guild.home.example",
        RUNTIME,
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("refused"), "{text}");
    // Others choose their names, but not how the terminal shows them.
    assert!(
        text.contains("done") && !text.contains('\u{202e}'),
        "{text:?}"
    );

    // The words of a refusal are theirs as well.
    let rude = async || {
        let error = format!("\u{1b}[2J{}", "x".repeat(5_000));
        (StatusCode::BAD_REQUEST, Json(ErrorBody { error }))
    };
    let (_dir, elsewhere) = away(&listen(Router::new().route("/v1/jobs", get(rude))).await);
    let (text, success) = hearthd_peer(&elsewhere, &["jobs", HOME]).await;
    assert!(!success && text.contains("\\u{1b}[2Jxxx"), "{text:?}");
    // They cannot push the warning off the screen either.
    assert!(text.contains("not signed by this peer"), "{text:?}");
    assert!(!text.contains('\u{1b}') && text.len() < 1_000, "{text:?}");

    // Prices that this Guild does not pay, and a broker that does not know us.
    let config = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("{config}[policy]\nmin_ncu_per_shard = 2.0\n"),
    )
    .unwrap();
    let (text, success) = hearthd_peer(&path, &["jobs", HOME]).await;
    assert!(success && text.contains("refused"), "{text}");
    let stranger = config.replace(AWAY, "guild.stranger.example");
    std::fs::write(&path, stranger).unwrap();
    let (text, success) = hearthd_peer(&path, &["jobs", HOME]).await;
    // An operator learns what is wrong, though a broker cannot prove itself to a stranger.
    assert!(!success && text.contains("not a member"), "{text}");
    assert!(text.contains("not signed by this peer"), "{text}");
}
