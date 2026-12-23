//! Authentication and wire behavior of the HTTP API.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::Utc;
use hearth_client::api::{JobStatus, Lease, LeaseRequest, SubmitJob};
use hearth_client::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, manifest_payload, request_payload,
    sha256_hex,
};
use hearth_core::{Identity, SecretKey, ShardReceipt, load_manifest};
use hearth_daemon::{Broker, BrokerPolicy, DRY_RUN_RUNTIME, GuildConfig, WorkerConfig, router};
use serde::Serialize;
use tempfile::TempDir;
use tower::ServiceExt;

const GUILD: &str = "guild.test.example";
const RUNTIME: &str =
    "vllm@sha256:1111111111111111111111111111111111111111111111111111111111111111";

struct Api {
    _dir: TempDir,
    broker: Arc<Broker>,
    router: Router,
}

fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

fn alice() -> Identity {
    Identity::new("github:alice", GUILD, key(1).public_key())
}

fn bob() -> Identity {
    Identity::new("github:bob", GUILD, key(2).public_key())
}

fn api() -> Api {
    let dir = tempfile::tempdir().unwrap();
    let config = GuildConfig {
        domain: GUILD.to_string(),
        listen: ([127, 0, 0, 1], 0).into(),
        data_dir: dir.path().to_path_buf(),
        approved_runtimes: vec![RUNTIME.to_string()],
        policy: BrokerPolicy {
            max_output_bytes: 1024,
            ..BrokerPolicy::default()
        },
    };
    let broker = Arc::new(Broker::with_dice(config, || Ok(0.999)).unwrap());
    broker.add_member(alice(), Utc::now()).unwrap();
    broker.add_member(bob(), Utc::now()).unwrap();
    Api {
        _dir: dir,
        router: router(Arc::clone(&broker)),
        broker,
    }
}

/// A request and what is signed about it; tests alter one or the other.
struct Signed {
    member: Identity,
    key: SecretKey,
    guild: &'static str,
    method: &'static str,
    target: String,
    timestamp_ms: i64,
    body: Vec<u8>,
}

impl Signed {
    fn new(member: Identity, key: SecretKey, method: &'static str, target: &str) -> Self {
        Self {
            member,
            key,
            guild: GUILD,
            method,
            target: target.to_string(),
            timestamp_ms: Utc::now().timestamp_millis(),
            body: Vec::new(),
        }
    }

    fn alice(method: &'static str, target: &str) -> Self {
        Self::new(alice(), key(1), method, target)
    }

    fn bob(method: &'static str, target: &str) -> Self {
        Self::new(bob(), key(2), method, target)
    }

    fn json(mut self, body: &impl Serialize) -> Self {
        self.body = serde_json::to_vec(body).unwrap();
        self
    }

    fn build(&self) -> Request<Body> {
        let id = self.member.canonical_id();
        let payload = request_payload(
            self.guild,
            &id,
            self.method,
            &self.target,
            self.timestamp_ms,
            &self.body,
        );
        Request::builder()
            .method(self.method)
            .uri(&self.target)
            .header(MEMBER_HEADER, &id)
            .header(TIMESTAMP_HEADER, self.timestamp_ms)
            .header(SIGNATURE_HEADER, self.key.sign(&payload))
            .body(Body::from(self.body.clone()))
            .unwrap()
    }
}

impl Api {
    async fn send(&self, request: Request<Body>) -> (StatusCode, Vec<u8>) {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, body.to_vec())
    }

    async fn status(&self, request: Request<Body>) -> StatusCode {
        self.send(request).await.0
    }

    async fn submit_job(&self) -> JobStatus {
        let manifest = manifest();
        let body = SubmitJob {
            signature: key(1).sign(&manifest_payload(GUILD, &manifest)),
            manifest,
        };
        let request = Signed::alice("POST", "/v1/jobs").json(&body).build();
        let (status, body) = self.send(request).await;
        assert_eq!(status, StatusCode::CREATED);
        serde_json::from_slice(&body).unwrap()
    }

    async fn lease(&self) -> Lease {
        let request = Signed::bob("POST", "/v1/leases").json(&offer()).build();
        let (status, body) = self.send(request).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice(&body).unwrap()
    }
}

fn offer() -> LeaseRequest {
    LeaseRequest {
        runtimes: vec![RUNTIME.to_string()],
        vram_gb: 24,
        primitives: vec![],
    }
}

fn manifest() -> String {
    format!(
        r#"
api_version = "hearth/v1alpha1"
kind = "AsyncJob"
[metadata]
name = "job"
author = "github:alice"
guild = "{GUILD}"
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
dataset_items = 1
[workload.params]
temperature = 0.8
seed = 7
[scheduling]
shard_size = 1
min_vram_gb = 16
ncu_per_shard = 1.0
spot_check_rate = 0.5
"#,
        digest = "3".repeat(64),
    )
}

#[tokio::test]
async fn only_fresh_requests_signed_by_a_member_are_accepted() {
    let api = api();
    let me = || Signed::alice("GET", "/v1/members/me");
    assert_eq!(api.status(me().build()).await, StatusCode::OK);

    let unsigned = Request::get("/v1/members/me").body(Body::empty()).unwrap();
    let mut wrong_key = me();
    wrong_key.key = key(2);
    let mut other_guild = me();
    other_guild.guild = "guild.other.example";
    let mut stale = me();
    stale.timestamp_ms -= 61_000;
    let mut early = me();
    early.timestamp_ms += 61_000;
    let mut extreme = me();
    extreme.timestamp_ms = i64::MIN;
    let stranger = Identity::new("github:eve", GUILD, key(9).public_key());
    let stranger = Signed::new(stranger, key(9), "GET", "/v1/members/me");
    let mut rejected = vec![unsigned];
    rejected.extend(
        [wrong_key, other_guild, stale, early, extreme, stranger].map(|request| request.build()),
    );
    for request in rejected {
        assert_eq!(api.status(request).await, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn a_signature_covers_the_method_target_and_body() {
    let api = api();
    let signed = Signed::bob("POST", "/v1/leases").json(&offer());
    assert_eq!(api.status(signed.build()).await, StatusCode::NO_CONTENT);

    let mut method = Signed::bob("GET", "/v1/jobs").build();
    *method.method_mut() = "POST".parse().unwrap();
    let mut target = Signed::bob("GET", "/v1/jobs").build();
    *target.uri_mut() = "/v1/members/me".parse().unwrap();
    let mut query = Signed::bob("GET", "/v1/jobs").build();
    *query.uri_mut() = "/v1/jobs?all=1".parse().unwrap();
    let mut body = signed.build();
    let bigger = LeaseRequest {
        vram_gb: 999,
        ..offer()
    };
    *body.body_mut() = Body::from(serde_json::to_vec(&bigger).unwrap());
    for request in [method, target, query, body] {
        assert_eq!(api.status(request).await, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn a_shard_travels_over_http_and_comes_back_as_an_artifact() {
    let api = api();
    let job = api.submit_job().await;
    let lease = api.lease().await;
    assert_eq!(lease.job_id, job.job_id);
    assert_eq!(lease.workload.params["temperature"].as_float(), Some(0.8));

    let lease_url = format!("/v1/leases/{}", lease.lease_id);
    let renew = Signed::bob("POST", &format!("{lease_url}/renew")).build();
    assert_eq!(api.status(renew).await, StatusCode::OK);
    let mut upload = Signed::bob("PUT", &format!("{lease_url}/output"));
    upload.body = b"{\"score\":1}\n".to_vec();
    assert_eq!(api.status(upload.build()).await, StatusCode::OK);

    // Values whose shortest decimal form is easy to misparse by one bit.
    let metrics = [
        0.1 + 0.2,
        1.0 / 3.0,
        5e-324,
        -0.0,
        1.797_693_134_862_315_7e308,
    ];
    let receipt = ShardReceipt {
        lease_id: lease.lease_id,
        job_id: lease.job_id,
        shard_index: lease.shard_index,
        worker: bob(),
        runtime: lease.runtime,
        output_sha256: sha256_hex(&upload.body),
        metrics: metrics
            .iter()
            .enumerate()
            .map(|(i, &value)| (format!("m{i}"), value))
            .collect::<BTreeMap<_, _>>(),
        signature: String::new(),
    }
    .signed(&key(2));
    let send = Signed::bob("POST", &format!("{lease_url}/receipt")).json(&receipt);
    assert_eq!(api.status(send.build()).await, StatusCode::NO_CONTENT);

    let artifact_url = format!("/v1/jobs/{}/artifact", job.job_id);
    let early = Signed::bob("GET", &artifact_url).build();
    assert_eq!(api.status(early).await, StatusCode::CONFLICT);
    api.broker.tick(Utc::now()).unwrap();
    let (status, body) = api.send(Signed::bob("GET", &artifact_url).build()).await;
    assert_eq!((status, body), (StatusCode::OK, upload.body));
}

#[tokio::test]
async fn errors_map_to_statuses_and_explain_themselves() {
    let api = api();
    api.submit_job().await;
    let lease = api.lease().await;

    let (status, body) = api.send(Signed::bob("GET", "/v1/jobs/nope").build()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, br#"{"error":"unknown job"}"#);

    let mut garbage = Signed::bob("POST", "/v1/leases");
    garbage.body = b"{".to_vec();
    assert_eq!(api.status(garbage.build()).await, StatusCode::BAD_REQUEST);

    let mut oversized = Signed::bob("PUT", &format!("/v1/leases/{}/output", lease.lease_id));
    oversized.body = vec![0; 1025];
    assert_eq!(
        api.status(oversized.build()).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );

    let not_theirs = format!("/v1/jobs/{}/cancel", lease.job_id);
    let cancel = Signed::bob("POST", &not_theirs).build();
    assert_eq!(api.status(cancel).await, StatusCode::FORBIDDEN);
}

#[test]
fn the_example_configurations_agree_with_the_code() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let guild = GuildConfig::load(&examples.join("guild.toml")).unwrap();
    assert!(guild.data_dir.ends_with("examples/guild-data"));
    let dry_run = DRY_RUN_RUNTIME.to_string();
    assert!(guild.approved_runtimes.contains(&dry_run));

    let worker = WorkerConfig::load(&examples.join("worker.toml")).unwrap();
    assert_eq!(worker.runtimes[0].reference, dry_run);
    let job = load_manifest(examples.join("dry-run.hearth.toml")).unwrap();
    assert_eq!(job.workload.runtimes, [dry_run]);
    assert_eq!(sha256_hex(b"hearth dry-run v1"), DRY_RUN_RUNTIME[22..]);
}
