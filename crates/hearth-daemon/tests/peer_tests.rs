//! What two Guilds tell each other, and what they do not believe (RFC-0008).

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::Utc;
use hearth_client::api::{JobStatus, SignedManifest, SubmitJob};
use hearth_client::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, job_id, manifest_payload, request_payload,
};
use hearth_core::{Identity, SecretKey, verify_signature};
use hearth_daemon::{Broker, GuildConfig, broker_key, router};
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

const HOME: &str = "guild.home.example";
const AWAY: &str = "guild.away.example";
const RUNTIME: &str =
    "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";

fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

/// A directory with the configuration of `HOME`, and what follows it.
fn guild_file(peers: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guild.toml");
    let text = format!(
        "domain = \"{HOME}\"\ndata_dir = \"data\"\napproved_runtimes = [\"{RUNTIME}\"]\n{peers}\n"
    );
    std::fs::write(&path, text).unwrap();
    (dir, path)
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
        (peer(AWAY, &one.to_uppercase(), ""), "malformed key"),
        // The ID of a member would let its owner speak for a Guild.
        (
            peer("github:bob@guild.away.example", &one, ""),
            "not a domain",
        ),
        (peer(AWAY, "ed25519:00", ""), "malformed key"),
        // An operator who limits a debt has to know that nothing does so yet.
        (
            peer(AWAY, &one, "credit_limit_ncu = 5.0"),
            "credit_limit_ncu",
        ),
    ] {
        let found = refusal(&peers);
        assert!(found.contains(reason), "{peers}: {found}");
    }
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
        "https://user:secret@hearth.away.example",
        "https://hearth.away.example/?to=",
        "https://hearth.away.example/#",
    ] {
        assert!(refused(bad), "{bad}");
    }
}

#[test]
fn a_broker_keeps_its_key_and_does_not_peer_with_itself() {
    let (dir, path) = guild_file("");
    let data = dir.path().join("data");
    // A Guild without peers needs no key.
    drop(Broker::open(GuildConfig::load(&path).unwrap()).unwrap());
    assert!(!data.join("broker.key").exists());
    let own = broker_key(&data).unwrap().public_key();
    assert_eq!(broker_key(&data).unwrap().public_key(), own);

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
    assert_eq!(open(&key(1).public_key()), Ok(()));
    let refused = open(&own).unwrap_err();
    assert!(refused.contains("our own broker"), "{refused}");
    assert_eq!(broker_key(&data).unwrap().public_key(), own);

    // A damaged key is the operator's to restore. A new one would be a stranger.
    std::fs::write(data.join("broker.key"), "").unwrap();
    assert!(broker_key(&data).is_err());
    assert!(open(&key(1).public_key()).is_err());
}

/// Key of the broker of `AWAY`.
fn away_key() -> SecretKey {
    key(100)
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
    home.broker
        .cancel_job(&requester, &shared, Utc::now())
        .unwrap();
    home.broker.tick(Utc::now()).unwrap();
    assert!(listed(Call::peer()).await.is_empty());
    let status: JobStatus = home.get(&Call::peer(), &format!("/v1/jobs/{shared}")).await;
    assert!(status.closed_at.is_some());
}

#[tokio::test]
async fn a_peer_can_only_read() {
    let home = home();
    let job = home.submit(&manifest("shared", true));
    for (method, target) in [
        ("GET", "/v1/members/me".to_string()),
        ("POST", "/v1/jobs".to_string()),
        ("POST", format!("/v1/jobs/{job}/cancel")),
        ("GET", format!("/v1/jobs/{job}/artifact")),
        ("POST", format!("/v1/jobs/{job}/publication")),
        ("POST", "/v1/leases".to_string()),
        ("POST", "/v1/leases/any/renew".to_string()),
        ("POST", "/v1/leases/any/release".to_string()),
        ("PUT", "/v1/leases/any/output".to_string()),
        ("GET", "/v1/leases/any/output".to_string()),
        ("POST", "/v1/leases/any/receipt".to_string()),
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
