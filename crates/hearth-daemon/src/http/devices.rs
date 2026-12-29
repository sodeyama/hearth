use super::{
    Answer, ApiError, Arc, Broker, IntoResponse, MEMBER_HEADER, Request, Response,
    SIGNATURE_HEADER, Shared, State, StatusCode, answer_payload, authenticate, blocking,
    header_text, unauthorized, verify_request,
};
use hearth_client::device::{OwnerRequest, Report, Target};
use hearth_core::names::is_lower_hex;
use serde::Serialize;

const MAX_BODY: usize = 16 * 1024;

async fn received(request: Request) -> Result<Request, ApiError> {
    let (parts, body) = request.into_parts();
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        super::to_bytes(body, MAX_BODY),
    )
    .await
    .map_err(|_| ApiError::new(StatusCode::REQUEST_TIMEOUT, "control request timed out"))?
    .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "invalid control body"))?;
    Ok(Request::from_parts(parts, super::Body::from(bytes)))
}

fn question(request: &Request) -> Result<String, ApiError> {
    if !request
        .uri()
        .query()
        .and_then(|s| s.strip_prefix("nonce="))
        .is_some_and(|s| is_lower_hex(s, 16))
    {
        return Err(unauthorized("invalid control nonce"));
    }
    Ok(header_text(request.headers(), SIGNATURE_HEADER)?.to_owned())
}

fn reply<T: Serialize>(
    broker: &Arc<Broker>,
    question: &str,
    result: Result<T, ApiError>,
) -> Result<Response, ApiError> {
    let key = broker
        .control_key
        .as_ref()
        .ok_or_else(|| unauthorized("device control is off"))?;
    let (status, answer) = match result {
        Ok(data) => (StatusCode::OK, Answer::json(&data)?),
        Err(err) if err.uncertain || err.status.is_server_error() => return Err(err),
        Err(err) => (err.status, Answer::json(&err.body())?),
    };
    let Answer::Json(body) = &answer else {
        unreachable!()
    };
    let signature = key.sign(&answer_payload(question, status.as_u16(), body));
    Ok((status, [(SIGNATURE_HEADER, signature)], answer).into_response())
}

pub(super) async fn manage_view(
    State(broker): Shared,
    request: Request,
) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let request = received(request).await?;
    let caller = authenticate(&broker, request, MAX_BODY).await?;
    let body: hearth_client::display::Manage = caller
        .json()
        .map_err(|_| unauthorized("invalid display request"))?;
    let result = blocking(&broker, move |b, _| {
        b.manage_display_clock(&caller.id(), &caller.request, &body, chrono::Utc::now)
    })
    .await;
    reply(&broker, &q, result)
}

pub(super) async fn display(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let request = received(request).await?;
    let invalid = || unauthorized("invalid display request");
    let id = header_text(request.headers(), MEMBER_HEADER)?
        .strip_prefix("display:")
        .filter(|v| is_lower_hex(v, 32))
        .ok_or_else(invalid)?
        .to_owned();
    let lookup = id.clone();
    let public = blocking(&broker, move |b, _| b.viewer_key(&lookup))
        .await
        .map_err(|e| {
            if e.status == StatusCode::FORBIDDEN {
                invalid()
            } else {
                e
            }
        })?;
    let (proof, bytes) = verify_request(&broker, request, &public, MAX_BODY)
        .await
        .map_err(|err| {
            if err.status == StatusCode::UNAUTHORIZED {
                invalid()
            } else {
                err
            }
        })?;
    let body: hearth_client::display::Read =
        serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if body.id != id {
        return Err(invalid());
    }
    let result = blocking(&broker, move |b, _| {
        b.read_display_clock(&proof, &body, chrono::Utc::now)
    })
    .await;
    reply(&broker, &q, result)
}

pub(super) async fn capacity(
    State(broker): Shared,
    request: Request,
) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let request = received(request).await?;
    let caller = authenticate(&broker, request, MAX_BODY).await?;
    let body = caller
        .json()
        .map_err(|_| unauthorized("invalid capacity request"))?;
    let result = blocking(&broker, move |b, _| {
        b.capacity_control(&caller.who, &caller.request, &body)
    })
    .await;
    reply(&broker, &q, result)
}

pub(super) async fn managed(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let request = received(request).await?;
    let caller = authenticate(&broker, request, MAX_BODY).await?;
    let body = caller
        .json()
        .map_err(|_| unauthorized("invalid managed observation"))?;
    let result = blocking(&broker, move |b, _| {
        b.inspect_managed(&caller.who, &caller.request, &body)
    })
    .await;
    reply(&broker, &q, result)
}

pub(super) async fn owner(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let signature = q.clone();
    let uri = request
        .uri()
        .path_and_query()
        .ok_or_else(|| unauthorized("invalid control target"))?
        .as_str()
        .to_owned();
    let request = received(request).await?;
    let caller = authenticate(&broker, request, MAX_BODY).await?;
    let body: OwnerRequest = caller
        .json()
        .map_err(|_| unauthorized("invalid device request"))?;
    let result = blocking(&broker, move |b, _| {
        b.owner_control_clock(
            &caller.id(),
            &caller.request,
            &body,
            Some(crate::store::devices::Evidence {
                signer: &caller.who.public_key,
                uri: &uri,
                body: &caller.body,
                signature: &signature,
            }),
            chrono::Utc::now,
        )
    })
    .await;
    reply(&broker, &q, result)
}

pub(super) async fn report(State(broker): Shared, request: Request) -> Result<Response, ApiError> {
    let q = question(&request)?;
    let request = received(request).await?;
    let invalid = || unauthorized("invalid device report");
    let arrival = request
        .extensions()
        .get::<super::ReceivedAt>()
        .ok_or_else(invalid)?
        .0;
    let target =
        Target::from_caller(header_text(request.headers(), MEMBER_HEADER)?).ok_or_else(invalid)?;
    let lookup = target.clone();
    let public = blocking(&broker, move |b, _| b.reporting_key(&lookup))
        .await
        .map_err(|e| {
            if e.status == StatusCode::FORBIDDEN {
                invalid()
            } else {
                e
            }
        })?;
    let (proof, bytes) = verify_request(&broker, request, &public, MAX_BODY)
        .await
        .map_err(|err| {
            if err.status == StatusCode::UNAUTHORIZED {
                invalid()
            } else {
                err
            }
        })?;
    let body: Report = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if body.target != target {
        return Err(invalid());
    }
    let result = blocking(&broker, move |b, _| {
        b.report(&proof, &body, arrival, chrono::Utc::now)
    })
    .await;
    reply(&broker, &q, result)
}
