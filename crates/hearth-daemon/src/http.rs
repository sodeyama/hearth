//! HTTP interface of the broker.
//!
//! Every route except `/healthz` requires a signed request (RFC-0002 §7). Brokers of
//! other Guilds can read shared jobs and work on them (RFC-0008 §4.4).

pub(crate) mod controller;
mod devices;

use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use hearth_client::api::{ErrorBody, JobStatus, MemberStatus, Renewal, StoredOutput, SubmitJob};
use hearth_client::auth::{
    MAX_CLOCK_SKEW_MS, MEMBER_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, answer_payload,
    answer_payload_of, request_payload, sha256_hex,
};
use hearth_core::{Identity, LedgerError, verify_signature};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_util::io::ReaderStream;

use crate::broker::{Broker, BrokerError, SignedRequest};
use crate::inputs::InputError;
use crate::peers::{PeerError, printable};

/// Largest JSON body. Only a receipt gets close, if its audit began before there were
/// samples and has to score tens of thousands of completions.
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;

/// How often expired leases, audit windows and deadlines are acted on.
const TICK: Duration = Duration::from_secs(10);

type Shared = State<Arc<Broker>>;

/// Serve the broker until `shutdown` completes.
pub async fn serve(
    broker: Arc<Broker>,
    listener: TcpListener,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let _controller = controller::claim(&broker.config().data_dir)?;
    broker.serving_audience().map_err(io::Error::other)?;
    let mut background = JoinSet::new(); // Aborts its tasks when dropped.
    background.spawn(housekeeping(Arc::clone(&broker)));
    if broker.config().policy.check_publications {
        background.spawn(check_publications(Arc::clone(&broker)));
    }
    if !broker.config().peers.is_empty() {
        background.spawn(follow_publications(Arc::clone(&broker), None));
    }
    for peer in &broker.config().peers {
        background.spawn(follow_publications(
            Arc::clone(&broker),
            Some(peer.domain.clone()),
        ));
        if peer.broker.is_some() {
            background.spawn(forward_results(Arc::clone(&broker), peer.domain.clone()));
        }
    }
    axum::serve(listener, router(broker))
        .with_graceful_shutdown(shutdown)
        .await
}

/// One task per peer reads statuses. One for the whole Guild streams files.
async fn follow_publications(broker: Arc<Broker>, peer: Option<String>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = broker.peer_reported.notified(), if peer.is_none() => {}
        }
        for _ in 0..64 {
            let next = match &peer {
                Some(peer) => broker.follow_one_publication(peer, Utc::now()).await,
                None => broker.check_one_peer_file(Utc::now()).await,
            };
            match next {
                Ok(true) => {}
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(
                        ?peer,
                        "checking peer publication failed: {}",
                        printable(&err.to_string())
                    );
                    break;
                }
            }
        }
    }
}

/// A slow peer cannot hold up another peer or the local clock.
async fn forward_results(broker: Arc<Broker>, domain: String) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = broker.outgoing[&domain].notified() => {}
        }
        // Bound a round even if the peer keeps giving us more work.
        for _ in 0..64 {
            match broker.forward_one(&domain, Utc::now()).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(err) => {
                    tracing::warn!(
                        peer = domain,
                        "forwarding failed: {}",
                        printable(&err.to_string())
                    );
                    break;
                }
            }
        }
    }
}

async fn housekeeping(broker: Arc<Broker>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if let Err(err) = blocking(&broker, |broker, now| broker.tick(now)).await {
            tracing::error!("housekeeping failed: {}", err.message);
        }
    }
}

/// Look at reported publications, one at a time, because each check downloads an
/// artifact. Leases do not wait for this.
async fn check_publications(broker: Arc<Broker>) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            () = broker.publication_reported() => {}
        }
        if let Err(err) = check_due_publications(&broker).await {
            tracing::error!("checking publications failed: {}", err.message);
        }
    }
}

async fn check_due_publications(broker: &Arc<Broker>) -> Result<(), ApiError> {
    for due in blocking(broker, |broker, now| broker.due_checks(now)).await? {
        let finding = broker.check_publication(&due).await;
        let job = blocking(broker, move |broker, now| {
            broker.record_finding(&due, finding, now)
        });
        if let Some(job) = job.await? {
            tracing::info!(
                job = job.job_id,
                escrow = ?job.escrow.status,
                problem = job.escrow.problem,
                "checked a publication"
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ReceivedAt(DateTime<Utc>);

/// Take the time before waiting for the member key or the upload limit.
async fn record_arrival(mut request: Request) -> Request {
    request.extensions_mut().insert(ReceivedAt(Utc::now()));
    request
}

/// Routes of the broker API.
pub fn router(broker: Arc<Broker>) -> Router {
    let mut router = Router::new();
    if broker.control_key.is_some() {
        router = router
            .route("/v1/devices/owner", post(devices::owner))
            .route("/v1/devices/managed", post(devices::managed))
            .route("/v1/devices/capacity", post(devices::capacity))
            .route("/v1/devices/report", post(devices::report))
            .route("/v1/devices/display-owner", post(devices::manage_view))
            .route("/v1/devices/display", post(devices::display));
    }
    router
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/members/me", get(member))
        .route("/v1/jobs", get(list_jobs).post(submit_job))
        .route("/v1/jobs/{job_id}", get(job))
        .route("/v1/jobs/{job_id}/manifest", get(manifest))
        .route("/v1/jobs/{job_id}/cancel", post(cancel_job))
        .route("/v1/jobs/{job_id}/artifact", get(artifact))
        .route("/v1/jobs/{job_id}/publication", post(claim_publication))
        .route("/v1/account", get(account))
        .route("/v1/leases", post(request_lease))
        .route("/v1/leases/{lease_id}/renew", post(renew_lease))
        .route("/v1/leases/{lease_id}/release", post(release_lease))
        .route(
            "/v1/leases/{lease_id}/output",
            put(store_output).get(output_to_score),
        )
        .route("/v1/leases/{lease_id}/receipt", post(submit_receipt))
        .layer(axum::middleware::map_request(record_arrival))
        .with_state(broker)
}

async fn member(State(broker): Shared, request: Request) -> Result<Json<MemberStatus>, ApiError> {
    let caller = authenticate(&broker, request, 0).await?;
    let status = blocking(&broker, move |broker, now| {
        broker.member_status(&caller.id(), now)
    });
    status.await.map(Json)
}

async fn list_jobs(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    answer(&broker, request, 0, |broker, caller, _| {
        Answer::json(&match caller.who {
            Sender::Member(_) => broker.jobs()?,
            Sender::Peer(_) => broker.shared_jobs()?,
        })
    })
    .await
}

async fn submit_job(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let caller = authenticate(&broker, request, MAX_JSON_BYTES).await?;
    let body = caller.json()?;
    // A task of its own goes on if the client hangs up. The broker acts on a request only
    // once, so a copy that came first and was abandoned would otherwise keep the job out.
    let job = tokio::spawn(accept_job(broker, caller, body))
        .await
        .map_err(|err| internal(&err))??;
    Ok((StatusCode::CREATED, Json(job)).into_response())
}

async fn accept_job(
    broker: Arc<Broker>,
    caller: Caller,
    body: SubmitJob,
) -> Result<JobStatus, ApiError> {
    let (caller, body, manifest) = blocking(&broker, move |broker, now| {
        broker.begin_submission(&caller.request, now)?;
        let manifest = broker.review_job(&caller.who, &body)?;
        Ok::<_, BrokerError>((caller, body, manifest))
    })
    .await?;
    let answers = broker.expected_answers(&manifest.workload).await?;
    let job = blocking(&broker, move |broker, now| {
        broker.submit_job(&caller.who, &body, &answers, now)
    })
    .await?;
    tracing::info!(
        job = job.job_id,
        requester = job.requester_id,
        "job accepted"
    );
    Ok(job)
}

async fn job(
    State(broker): Shared,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer(&broker, request, 0, move |broker, caller, _| {
        match caller.who {
            Sender::Member(_) => Answer::json(&broker.job_status(&job_id)?),
            Sender::Peer(_) => Answer::json(&broker.peer_job_status(&job_id)?),
        }
    })
    .await
}

async fn manifest(
    State(broker): Shared,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer(&broker, request, 0, move |broker, caller, _| {
        caller.who.require_access(broker, &job_id)?;
        Answer::json(&broker.signed_manifest(&job_id)?)
    })
    .await
}

async fn cancel_job(
    State(broker): Shared,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Json<JobStatus>, ApiError> {
    let caller = authenticate(&broker, request, 0).await?;
    let status = blocking(&broker, move |broker, now| {
        broker.cancel_job(&caller.id(), &job_id, &caller.request, now)
    });
    status.await.map(Json)
}

/// The verified outputs in shard order, streamed as one file.
async fn artifact(
    State(broker): Shared,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    authenticate(&broker, request, 0).await?;
    let files = blocking(&broker, move |broker, _| broker.artifact_files(&job_id)).await?;
    Ok(stream_files(files))
}

fn stream_files(files: Vec<PathBuf>) -> Response {
    let bytes = stream::iter(files)
        .then(tokio::fs::File::open)
        .map_ok(ReaderStream::new)
        .try_flatten();
    let content_type = [(header::CONTENT_TYPE, "application/octet-stream")];
    (content_type, Body::from_stream(bytes)).into_response()
}

async fn claim_publication(
    State(broker): Shared,
    Path(job_id): Path<String>,
    request: Request,
) -> Result<Json<JobStatus>, ApiError> {
    let caller = authenticate(&broker, request, MAX_JSON_BYTES).await?;
    let claim = caller.json()?;
    let status = blocking(&broker, move |broker, now| {
        broker.claim_publication(&caller.id(), &job_id, &caller.request, &claim, now)
    });
    status.await.map(Json)
}

async fn account(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let query = request.uri().query().unwrap_or_default().to_owned();
    answer(&broker, request, 0, move |broker, caller, _| {
        let Sender::Peer(domain) = &caller.who else {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "only a peer has an account here",
            ));
        };
        // Read the cursor after authentication so a malformed one gets a signed refusal.
        let after = query
            .strip_prefix("after=")
            .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "expected ?after=<number>"))?;
        Answer::json(&broker.account_for(domain, after)?)
    })
    .await
}

/// `204 No Content` means there is nothing for this worker right now.
async fn request_lease(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    answer_async(
        &broker,
        request,
        MAX_JSON_BYTES,
        |broker, caller| async move {
            let lease = match &caller.who {
                Sender::Member(id) if broker.visits_peers() => {
                    let worker = id.clone();
                    let offer = caller.json()?;
                    // Finish the recorded poll even if a copy came first and hung up.
                    tokio::spawn(async move {
                        broker.lease_for_member(worker, caller.request, offer).await
                    })
                    .await
                    .map_err(|err| internal(&err))??
                }
                _ => {
                    blocking(&broker, move |broker, now| {
                        let lease = match &caller.who {
                            Sender::Member(id) => {
                                broker.request_lease(id, &caller.request, &caller.json()?, now)?
                            }
                            Sender::Peer(domain) => broker.request_lease_for_peer(
                                domain,
                                &caller.request,
                                &caller.json()?,
                                now,
                            )?,
                        };
                        Ok::<_, ApiError>(lease)
                    })
                    .await?
                }
            };
            match lease {
                Some(lease) => Answer::json(&lease),
                None => Ok(Answer::Empty),
            }
        },
    )
    .await
}

async fn renew_lease(
    State(broker): Shared,
    Path(lease_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer_async(&broker, request, 0, move |broker, caller| async move {
        let expires_at = match caller.who {
            Sender::Member(id) if !broker.config().peers.is_empty() => {
                tokio::spawn(
                    async move { broker.renew_for_member(id, lease_id, caller.request).await },
                )
                .await
                .map_err(|err| internal(&err))??
            }
            who => {
                blocking(&broker, move |broker, now| {
                    broker.renew_lease(who.holder(), &lease_id, &caller.request, now)
                })
                .await?
            }
        };
        Answer::json(&Renewal { expires_at })
    })
    .await
}

async fn release_lease(
    State(broker): Shared,
    Path(lease_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer(&broker, request, 0, move |broker, caller, now| {
        broker.release_lease(caller.who.holder(), &lease_id, &caller.request, now)?;
        Ok(Answer::Empty)
    })
    .await
}

async fn store_output(
    State(broker): Shared,
    Path(lease_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    let holder = header_text(request.headers(), MEMBER_HEADER)?.to_owned();
    let id = lease_id.clone();
    let limit = blocking(&broker, move |broker, _| broker.output_limit(&holder, &id)).await?;
    answer(&broker, request, limit, move |broker, caller, now| {
        let sha256 = broker.store_output(caller.who.holder(), &lease_id, &caller.body, now)?;
        Answer::json(&StoredOutput { sha256 })
    })
    .await
}

async fn output_to_score(
    State(broker): Shared,
    Path(lease_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer_async(&broker, request, 0, move |broker, caller| async move {
        if let Sender::Member(id) = &caller.who
            && !broker.config().peers.is_empty()
        {
            broker
                .fetch_score_input(id.clone(), lease_id.clone())
                .await?;
        }
        let (path, sha256) = blocking(&broker, move |broker, now| {
            broker.output_to_score(caller.who.holder(), &lease_id, now)
        })
        .await?;
        Ok(Answer::File { path, sha256 })
    })
    .await
}

async fn submit_receipt(
    State(broker): Shared,
    Path(lease_id): Path<String>,
    request: Request,
) -> Result<Response, ApiError> {
    answer(
        &broker,
        request,
        MAX_JSON_BYTES,
        move |broker, caller, now| {
            broker.submit_receipt(caller.who.holder(), &lease_id, &caller.json()?, now)?;
            // Say nothing about whether the shard will be audited.
            Ok(Answer::Empty)
        },
    )
    .await
}

/// A request with a signature that has been verified, and who sent it.
struct Caller<W = Identity> {
    who: W,
    request: SignedRequest,
    body: Bytes,
}

impl Caller {
    fn id(&self) -> String {
        self.who.canonical_id()
    }
}

impl<W> Caller<W> {
    fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_slice(&self.body)
            .map_err(|err| ApiError::new(StatusCode::BAD_REQUEST, format!("invalid body: {err}")))
    }
}

/// Who may use the routes that call [`answer`].
enum Sender {
    Member(String),
    /// The broker of another Guild, known by its domain.
    Peer(String),
}

impl Sender {
    fn holder(&self) -> &str {
        match self {
            Self::Member(id) | Self::Peer(id) => id,
        }
    }

    fn require_access(&self, broker: &Broker, job_id: &str) -> Result<(), BrokerError> {
        match self {
            Self::Member(_) => Ok(()),
            Self::Peer(_) => broker.require_shared(job_id),
        }
    }
}

enum Answer {
    Json(Vec<u8>),
    Empty,
    File { path: PathBuf, sha256: [u8; 32] },
}

impl Answer {
    fn json(value: &impl Serialize) -> Result<Self, ApiError> {
        let body = serde_json::to_vec(value).map_err(|err| internal(&err))?;
        Ok(Self::Json(body))
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        match self {
            Self::Json(body) => {
                ([(header::CONTENT_TYPE, "application/json")], body).into_response()
            }
            Self::Empty => StatusCode::NO_CONTENT.into_response(),
            Self::File { path, .. } => stream_files(vec![path]),
        }
    }
}

async fn answer(
    broker: &Arc<Broker>,
    request: Request,
    max_body: usize,
    work: impl FnOnce(&Broker, &Caller<Sender>, DateTime<Utc>) -> Result<Answer, ApiError>
    + Send
    + 'static,
) -> Result<Response, ApiError> {
    answer_async(
        broker,
        request,
        max_body,
        move |broker, caller| async move {
            blocking(&broker, move |broker, now| work(broker, &caller, now)).await
        },
    )
    .await
}

/// Answer a member or a peer. Routes that do not call this are closed to peers.
///
/// Sign an answer to a peer only after checking its request. Never vouch for a
/// refusal if another copy of the request may have succeeded (RFC-0008 §4.4).
async fn answer_async<F: Future<Output = Result<Answer, ApiError>> + Send>(
    broker: &Arc<Broker>,
    request: Request,
    max_body: usize,
    work: impl FnOnce(Arc<Broker>, Caller<Sender>) -> F + Send,
) -> Result<Response, ApiError> {
    let name = header_text(request.headers(), MEMBER_HEADER)?;
    let Some((peer, key)) = broker.peer(name) else {
        let Caller { who, request, body } = authenticate(broker, request, max_body).await?;
        let caller = Caller {
            who: Sender::Member(who.canonical_id()),
            request,
            body,
        };
        let answer = work(Arc::clone(broker), caller).await?;
        return Ok(answer.into_response());
    };
    let question = header_text(request.headers(), SIGNATURE_HEADER)?.to_string();
    // Without a signature, because this may not be what the peer sent. Somebody could show
    // the refusal of an altered request as the answer to the real one.
    let (request, body) = verify_request(broker, request, &peer.public_key, max_body).await?;
    let caller = Caller {
        who: Sender::Peer(peer.domain.clone()),
        request,
        body,
    };
    let (status, answer) = match work(Arc::clone(broker), caller).await {
        Ok(Answer::Empty) => (StatusCode::NO_CONTENT, Answer::Empty),
        Ok(answer) => (StatusCode::OK, answer),
        Err(err) if err.uncertain => return Err(err),
        Err(err) => (err.status, Answer::json(&err.body())?),
    };
    let payload = match &answer {
        Answer::Json(body) => answer_payload(&question, status.as_u16(), body),
        Answer::Empty => answer_payload(&question, status.as_u16(), &[]),
        // Sign what the broker stored. Stream the file without reading it twice.
        Answer::File { sha256, .. } => answer_payload_of(&question, status.as_u16(), *sha256),
    };
    let signature = key.sign(&payload);
    Ok((status, [(SIGNATURE_HEADER, signature)], answer).into_response())
}

async fn authenticate(
    broker: &Arc<Broker>,
    request: Request,
    max_body: usize,
) -> Result<Caller, ApiError> {
    // Look the member up before reading what may be a large body.
    let id = header_text(request.headers(), MEMBER_HEADER)?.to_string();
    let identity = blocking(broker, move |broker, _| broker.identity(&id))
        .await
        .map_err(|err| match err.status {
            StatusCode::NOT_FOUND => unauthorized("not a member of this Guild"),
            _ => err,
        })?;
    let (request, body) = verify_request(broker, request, &identity.public_key, max_body).await?;
    Ok(Caller {
        who: identity,
        request,
        body,
    })
}

/// Check that whoever has this key signed the request just now, and return it and its body.
async fn verify_request(
    broker: &Arc<Broker>,
    request: Request,
    public_key: &str,
    max_body: usize,
) -> Result<(SignedRequest, Bytes), ApiError> {
    let (parts, body) = request.into_parts();
    let caller = header_text(&parts.headers, MEMBER_HEADER)?;
    let signature = header_text(&parts.headers, SIGNATURE_HEADER)?;
    let signed_at = header_text(&parts.headers, TIMESTAMP_HEADER)?
        .parse()
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .ok_or_else(|| unauthorized("malformed timestamp"))?;
    let ReceivedAt(received) = parts
        .extensions
        .get::<ReceivedAt>()
        .expect("the router records when the headers arrive");
    let ahead_ms = (signed_at - *received).num_milliseconds();
    let wrong_time =
        || unauthorized("the request is too old, or a clock is wrong by more than a minute");
    if ahead_ms < -MAX_CLOCK_SKEW_MS {
        return Err(wrong_time());
    }
    let body = to_bytes(body, max_body).await.map_err(|_| {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("cannot read the body, or it exceeds {max_body} bytes"),
        )
    })?;

    let target = parts
        .uri
        .path_and_query()
        .map_or("/", |target| target.as_str());
    let payload = request_payload(
        &broker.config().domain,
        caller,
        parts.method.as_str(),
        target,
        signed_at.timestamp_millis(),
        &body,
    );
    verify_signature(public_key, &payload, signature)
        .map_err(|err| unauthorized(format!("request signature: {err}")))?;
    let sha256 = sha256_hex(payload.as_bytes());
    let request = SignedRequest { sha256, signed_at };
    if ahead_ms > MAX_CLOCK_SKEW_MS {
        if !parts.method.is_safe() {
            let member_id = caller.to_string();
            blocking(broker, move |broker, now| {
                broker.remember_early(&member_id, &request, now)
            })
            .await?;
        }
        return Err(wrong_time());
    }
    Ok((request, body))
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, ApiError> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| unauthorized(format!("missing or malformed {name} header")))
}

/// Run a broker operation, which blocks on disk, off the async threads.
async fn blocking<T: Send + 'static, E: Into<ApiError> + Send + 'static>(
    broker: &Arc<Broker>,
    work: impl FnOnce(&Broker, DateTime<Utc>) -> Result<T, E> + Send + 'static,
) -> Result<T, ApiError> {
    let broker = Arc::clone(broker);
    match tokio::task::spawn_blocking(move || work(&broker, Utc::now())).await {
        Ok(result) => result.map_err(Into::into),
        Err(err) => Err(internal(&err)),
    }
}

/// An error response: a status and a message that is safe to show.
struct ApiError {
    status: StatusCode,
    message: String,
    uncertain: bool,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            uncertain: false,
        }
    }

    fn body(self) -> ErrorBody {
        ErrorBody {
            error: self.message,
        }
    }
}

fn unauthorized(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, message)
}

/// Log the cause and keep it out of the response.
fn internal(cause: &dyn std::error::Error) -> ApiError {
    tracing::error!("internal error: {cause}");
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

impl From<PeerError> for ApiError {
    fn from(err: PeerError) -> Self {
        if let PeerError::Job(local) = err {
            return Self::from(local);
        }
        tracing::warn!("peer request failed: {}", printable(&err.to_string()));
        if err.refusal() {
            Self::new(StatusCode::CONFLICT, "the peer refused this request")
        } else {
            Self::new(StatusCode::BAD_GATEWAY, "no verified reply from the peer")
        }
    }
}

impl From<BrokerError> for ApiError {
    fn from(err: BrokerError) -> Self {
        let status = match err {
            BrokerError::Uncertain(cause) => {
                let mut error = Self::from(*cause);
                error.uncertain = !error.status.is_server_error();
                return error;
            }
            BrokerError::Unauthorized(_) => StatusCode::FORBIDDEN,
            BrokerError::NotFound(_) => StatusCode::NOT_FOUND,
            // A dataset that does not exist is the requester's mistake.
            BrokerError::Inputs(InputError::Http(ref err))
                if !err.status().is_some_and(|status| status.is_client_error()) =>
            {
                StatusCode::BAD_GATEWAY
            }
            BrokerError::Invalid(_)
            | BrokerError::Inputs(
                InputError::Reference(_) | InputError::Refused(_) | InputError::Http(_),
            )
            | BrokerError::Manifest(_)
            | BrokerError::Ledger(LedgerError::InvalidParameter(_)) => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            BrokerError::Conflict(_) | BrokerError::Ledger(_) => StatusCode::CONFLICT,
            BrokerError::Database(_)
            | BrokerError::Account(_)
            | BrokerError::Storage(_)
            | BrokerError::Inputs(InputError::Io(_)) => return internal(&err),
        };
        Self::new(status, err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}
