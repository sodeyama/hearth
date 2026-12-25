//! Authentication and wire behavior of the HTTP API.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderValue, Request, StatusCode, Uri};
use axum::routing::{get, post};
use chrono::Utc;
use futures_util::{StreamExt, stream};
use hearth_client::api::{JobStatus, Lease, LeaseRequest, PublicationClaim, SubmitJob};
use hearth_client::auth::{
    MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, manifest_payload, request_payload,
    sha256_hex,
};
use hearth_client::{Client, Credentials};
use hearth_core::{Identity, Score, SecretKey, ShardReceipt, load_manifest};
use hearth_daemon::{
    Broker, BrokerPolicy, DRY_RUN_RUNTIME, GuildConfig, InputStore, WorkerConfig, router,
};
use serde::Serialize;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::Notify;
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
        peers: vec![],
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
        self.submit(manifest()).await
    }

    async fn submit(&self, manifest: String) -> JobStatus {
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

/// A Guild with this many jobs of one shard.
async fn api_with_jobs(jobs: u32) -> Api {
    let api = api();
    for i in 0..jobs {
        let name = format!("name = \"job-{i}\"");
        api.submit(manifest().replace("name = \"job\"", &name))
            .await;
    }
    api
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
async fn a_copy_of_a_request_for_a_lease_gets_the_same_one() {
    let api = api_with_jobs(3).await;
    let request = Signed::bob("POST", "/v1/leases").json(&offer());
    let lease = async |request| -> String {
        let (status, body) = api.send(request).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice::<Lease>(&body).unwrap().lease_id
    };
    let original = lease(request.build()).await;
    assert_eq!(lease(request.build()).await, original);

    // Writing the same time in another way does not make a copy a new request.
    let mut disguised = request.build();
    let time = HeaderValue::from_str(&format!("+0{}", request.timestamp_ms)).unwrap();
    disguised.headers_mut().insert(TIMESTAMP_HEADER, time);
    assert_eq!(lease(disguised).await, original);

    // The same words from another member, or at another time, are another request.
    let mut later = Signed::bob("POST", "/v1/leases").json(&offer());
    later.timestamp_ms = request.timestamp_ms + 1;
    let mut others = Signed::alice("POST", "/v1/leases").json(&offer());
    others.timestamp_ms = request.timestamp_ms;
    let (later, others) = (lease(later.build()).await, lease(others.build()).await);
    assert!(later != original && others != original && later != others);
}

#[tokio::test]
async fn two_machines_of_a_member_never_send_the_same_request() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let targets = Arc::clone(&seen);
    let app = Router::new().route(
        "/v1/leases",
        post(async move |uri: Uri| {
            targets.lock().unwrap().push(uri.to_string());
            StatusCode::NO_CONTENT
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    for _ in 0..2 {
        let client = Client::new(&url, Credentials::new("github:bob", GUILD, key(2))).unwrap();
        assert!(client.request_lease(&offer()).await.unwrap().is_none());
    }
    let seen = seen.lock().unwrap();
    assert!(seen.len() == 2 && seen[0] != seen[1], "{seen:?}");
}

#[tokio::test]
async fn a_request_that_came_too_early_does_not_become_good_later() {
    let api = api_with_jobs(2).await;
    let ahead = |mut request: Signed| {
        request.timestamp_ms += 65_000;
        request
    };
    let bobs = ahead(Signed::bob("POST", "/v1/leases").json(&offer()));
    let others = ahead(Signed::alice("POST", "/v1/leases").json(&offer()));
    assert_eq!(api.status(bobs.build()).await, StatusCode::UNAUTHORIZED);
    // One that changes nothing takes no space, because its copy does no harm.
    let harmless = ahead(Signed::bob("GET", "/v1/jobs")).build();
    assert_eq!(api.status(harmless).await, StatusCode::UNAUTHORIZED);
    let db = rusqlite::Connection::open(api._dir.path().join("guild.db")).unwrap();
    let early = "SELECT COUNT(*) FROM requests WHERE early_from IS NOT NULL";
    let early: u32 = db.query_row(early, [], |row| row.get(0)).unwrap();
    assert_eq!(early, 1);

    tokio::time::sleep(Duration::from_millis(5_500)).await;
    // The time is right now, but the broker has refused one of them before.
    assert_eq!(api.status(bobs.build()).await, StatusCode::CONFLICT);
    assert_eq!(api.status(others.build()).await, StatusCode::OK);
}

#[tokio::test]
async fn the_body_of_a_request_has_to_arrive_in_time() {
    let api = api_with_jobs(1).await;
    let lease = api.lease().await;
    let target = format!("/v1/leases/{}/renew", lease.lease_id);
    let renew = async |age_ms| {
        let mut request = Signed::bob("POST", &target);
        request.timestamp_ms -= age_ms;
        let (parts, body) = request.build().into_parts();
        // Its headers come at once, and it ends a while later.
        let end = stream::once(async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Ok(Bytes::new())
        });
        let body = Body::from_stream(body.into_data_stream().chain(end));
        api.status(Request::from_parts(parts, body)).await
    };
    let (in_time, too_late) = tokio::join!(renew(50_000), renew(57_000));
    assert_eq!(in_time, StatusCode::OK);
    // Not 401, which would mean that its headers were too late already.
    assert_eq!(too_late, StatusCode::FORBIDDEN);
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
        scores: vec![],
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
    assert_eq!((status, &body), (StatusCode::OK, &upload.body));

    let report = |path: &str| {
        let claim = PublicationClaim {
            revision: "a".repeat(40),
            path: path.to_string(),
            sha256: sha256_hex(&upload.body),
        };
        let target = format!("/v1/jobs/{}/publication", job.job_id);
        Signed::alice("POST", &target).json(&claim)
    };
    let (wrong, right) = (report("wrong.jsonl"), report("right.jsonl"));
    assert_eq!(api.status(wrong.build()).await, StatusCode::OK);
    assert_eq!(api.status(right.build()).await, StatusCode::OK);
    assert_eq!(api.status(wrong.build()).await, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_receipt_for_the_largest_shard_fits_into_a_request() {
    let api = api();
    api.submit_job().await;
    let lease = api.lease().await;
    let receipt = ShardReceipt {
        lease_id: lease.lease_id.clone(),
        job_id: lease.job_id,
        shard_index: lease.shard_index,
        worker: bob(),
        runtime: lease.runtime,
        output_sha256: sha256_hex(b""),
        metrics: BTreeMap::new(),
        // As many as a manifest allows, in the longest notation there is.
        scores: vec![Score::from([-1.234_567_890_123_456_7e-300; 2]); 32_768],
        signature: String::new(),
    }
    .signed(&key(2));
    let target = format!("/v1/leases/{}/receipt", lease.lease_id);
    let send = |receipt| Signed::bob("POST", &target).json(receipt).build();
    // Nothing was uploaded, but the broker verified the signature over all of it.
    assert_eq!(api.status(send(&receipt)).await, StatusCode::CONFLICT);
    let mut longer = receipt.clone();
    longer.scores.extend_from_within(..);
    let status = api.status(send(&longer)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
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

    // This lease is for writing an output, and it is Bob's.
    let output = format!("/v1/leases/{}/output", lease.lease_id);
    for (request, expected) in [
        (Signed::bob("GET", &output), StatusCode::CONFLICT),
        (Signed::alice("GET", &output), StatusCode::NOT_FOUND),
    ] {
        assert_eq!(api.status(request.build()).await, expected);
    }
    let unsigned = Request::get(&output).body(Body::empty()).unwrap();
    assert_eq!(api.status(unsigned).await, StatusCode::UNAUTHORIZED);

    let not_theirs = format!("/v1/jobs/{}/cancel", lease.job_id);
    let cancel = Signed::bob("POST", &not_theirs).build();
    assert_eq!(api.status(cancel).await, StatusCode::FORBIDDEN);
}

/// A hub that serves one dataset, and counts how often it was asked.
async fn hub(dataset: &'static str) -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    let app = Router::new().route(
        "/datasets/lab/sums/resolve/{commit}/sums.jsonl",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async move { dataset }
        }),
    );
    (serve(app).await, requests)
}

/// Serve this until the test ends. Returns its URL.
async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// A Guild whose broker downloads from the hub at `url`.
fn api_with_hub(url: &str) -> Api {
    let Api { _dir, broker, .. } = api();
    let inputs = InputStore::with_hub(_dir.path().to_path_buf(), url).unwrap();
    let broker = Arc::into_inner(broker).unwrap().with_inputs(inputs);
    let broker = Arc::new(broker);
    Api {
        _dir,
        router: router(Arc::clone(&broker)),
        broker,
    }
}

/// Submit a scored job over `dataset` to a broker that uses the hub at `url`.
async fn submit_scored(url: &str, manifest: &str) -> (StatusCode, String) {
    let Api { _dir, router, .. } = api_with_hub(url);
    let mut answer = (StatusCode::OK, String::new());
    // The second job over the same dataset needs no download.
    for name in ["first", "second"] {
        let manifest = manifest.replace("name = \"job\"", &format!("name = \"{name}\""));
        let body = SubmitJob {
            signature: key(1).sign(&manifest_payload(GUILD, &manifest)),
            manifest,
        };
        let request = Signed::alice("POST", "/v1/jobs").json(&body).build();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        answer = (status, String::from_utf8(body.to_vec()).unwrap());
    }
    answer
}

#[tokio::test]
async fn a_scored_job_is_accepted_once_its_answers_are_known() {
    const DATASET: &str = "{\"q\":\"1+1\",\"a\":2}\n{\"q\":\"half\",\"a\":\"1/2\"}\n";
    let commit = "a5339a4131f135d0fdc6a5c8b5bbed2753bbe0f3";
    let scored = manifest()
        .replace(
            "hf://org/data",
            &format!("hf://datasets/lab/sums@{commit}/sums.jsonl"),
        )
        .replace(&"3".repeat(64), &sha256_hex(DATASET.as_bytes()))
        .replace("dataset_items = 1", "dataset_items = 2")
        + "[workload.verifier]\nname = \"hearth.verifiers.numeric_answer_v1\"\nanswer_field = \"a\"\n";
    let (url, requests) = hub(DATASET).await;

    let (status, body) = submit_scored(&url, &scored).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body.contains("dataset item 1: no readable answer in 'a'"),
        "{body}"
    );
    assert_eq!(requests.swap(0, Ordering::SeqCst), 1);

    const READABLE: &str = "{\"q\":\"1+1\",\"a\":2}\n{\"q\":\"half\",\"a\":\"0.5\"}\n";
    let (url, requests) = hub(READABLE).await;
    let readable = scored.replace(
        &sha256_hex(DATASET.as_bytes()),
        &sha256_hex(READABLE.as_bytes()),
    );
    let (status, body) = submit_scored(&url, &readable).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(requests.swap(0, Ordering::SeqCst), 1);

    // Refused before anything is downloaded.
    let unapproved = readable.replace(RUNTIME, &RUNTIME.replace('1', "2"));
    let (status, _) = submit_scored(&url, &unapproved).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(requests.load(Ordering::SeqCst), 0);

    let missing = readable.replace("sums.jsonl", "other.jsonl");
    let (status, body) = submit_scored(&url, &missing).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = submit_scored("http://127.0.0.1:1", &readable).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
}

const SUMS: &str = "{\"a\":2}\n";

/// Alice submits a job that is scored with the answers in `SUMS`.
fn submission() -> Signed {
    let commit = "a5339a4131f135d0fdc6a5c8b5bbed2753bbe0f3";
    let manifest = manifest()
        .replace(
            "hf://org/data",
            &format!("hf://datasets/lab/sums@{commit}/sums.jsonl"),
        )
        .replace(&"3".repeat(64), &sha256_hex(SUMS.as_bytes()))
        + "[workload.verifier]\nname = \"hearth.verifiers.numeric_answer_v1\"\nanswer_field = \"a\"\n";
    Signed::alice("POST", "/v1/jobs").json(&SubmitJob {
        signature: key(1).sign(&manifest_payload(GUILD, &manifest)),
        manifest,
    })
}

#[tokio::test]
async fn a_copy_of_a_refused_submission_is_refused() {
    // A hub that is down when it is asked first.
    let requests = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/datasets/lab/sums/resolve/{commit}/sums.jsonl",
        get(
            async move || match requests.fetch_add(1, Ordering::SeqCst) {
                0 => Err(StatusCode::SERVICE_UNAVAILABLE),
                _ => Ok(SUMS),
            },
        ),
    );
    let api = api_with_hub(&serve(app).await);
    let mut request = submission();
    assert_eq!(api.status(request.build()).await, StatusCode::BAD_GATEWAY);
    // Alice does not expect the job any more.
    assert_eq!(api.status(request.build()).await, StatusCode::CONFLICT);
    assert!(api.broker.jobs().unwrap().is_empty());
    request.timestamp_ms += 1;
    assert_eq!(api.status(request.build()).await, StatusCode::CREATED);
}

#[tokio::test]
async fn an_abandoned_copy_does_not_keep_a_job_out() {
    // A hub that answers when the test allows it.
    let (asked, allowed) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let hub = (Arc::clone(&asked), Arc::clone(&allowed));
    let app = Router::new().route(
        "/datasets/lab/sums/resolve/{commit}/sums.jsonl",
        get(async move || {
            hub.0.notify_one();
            hub.1.notified().await;
            SUMS
        }),
    );
    let api = api_with_hub(&serve(app).await);
    let request = submission();
    // The copy comes first, and whoever sent it hangs up during the download.
    tokio::select! {
        status = api.status(request.build()) => panic!("{status}"),
        () = asked.notified() => {}
    }
    assert_eq!(api.status(request.build()).await, StatusCode::CONFLICT);
    allowed.notify_one();
    let jobs = async || {
        while api.broker.jobs().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let submitted = tokio::time::timeout(Duration::from_secs(10), jobs()).await;
    submitted.expect("the job is there, though the client is gone");
    // If Alice submits it again, she learns of it.
    let job = api.broker.jobs().unwrap().remove(0).job_id;
    let (status, body) = api.send(submission().build()).await;
    let body = String::from_utf8(body).unwrap();
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.contains(&job), "{body}");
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

#[test]
fn a_guild_cannot_accept_outputs_that_workers_do_not_download() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guild.toml");
    let example = include_str!("../../../examples/guild.toml");
    for (bytes, accepted) in [("67108864", true), ("67108865", false)] {
        std::fs::write(&path, example.replace("67108864", bytes)).unwrap();
        assert_eq!(GuildConfig::load(&path).is_ok(), accepted, "{bytes}");
    }
}
