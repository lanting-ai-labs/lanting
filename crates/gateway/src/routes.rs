//! The HTTP handlers of the gateway.
//!
//! The paths, request bodies and response fields follow
//! `apps/client/src/api.ts` and `apps/client/src/sse.ts` exactly, so the NSH
//! client works without a translation layer:
//!
//! | Method | Path | Body | Response |
//! | --- | --- | --- | --- |
//! | `GET` | `/healthz` | — | `{"status":"ok"}` |
//! | `GET` | `/sessions` | — | `Session[]` |
//! | `POST` | `/sessions` | `{ "title"?: string }` | `Session` |
//! | `POST` | `/sessions/{id}/runs` | `{ "input": { "type": "text", "text": string } }` | `Run` |
//! | `POST` | `/runs/{id}/cancel` | — | `Run` |
//! | `GET` | `/runs/{id}/events?from_seq=N` | — | `text/event-stream` |
//!
//! Every handler except `/healthz` takes the [`Auth`] extractor and checks
//! `authz::can` before touching storage.

use auth::{Auth, Principal};
use authz::Action;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use types::{RunId, SessionId};

use crate::error::ApiError;
use crate::sse::{event_stream, last_event_id, resolve_from_seq};
use crate::state::{AppState, RunView, SessionView};

/// `GET /healthz` — liveness probe, deliberately unauthenticated.
pub async fn healthz() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

/// `GET /sessions` — the sessions of the caller's space.
pub async fn list_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    authorize(principal, Action::ReadSession)?;

    let sessions = state
        .backend
        .list_sessions(principal.tenant_id, principal.space_id)
        .await?;

    Ok(Json(sessions))
}

/// Request body of `POST /sessions`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateSessionRequest {
    /// Optional title; the client omits it for a new session.
    #[serde(default)]
    pub title: Option<String>,
}

/// `POST /sessions` — creates a session in the caller's space.
pub async fn create_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<SessionView>), ApiError> {
    authorize(principal, Action::CreateSession)?;

    let title = body.title.unwrap_or_default();
    let session = state
        .backend
        .create_session(principal.tenant_id, principal.space_id, title.trim())
        .await?;

    Ok((StatusCode::CREATED, Json(session)))
}

/// The `input` of a run, as `apps/client/src/api.ts` sends it.
#[derive(Debug, Deserialize)]
pub struct RunInput {
    /// Input kind; only `text` is understood in M0.
    #[serde(rename = "type")]
    pub kind: String,
    /// The user's text.
    #[serde(default)]
    pub text: String,
}

/// Request body of `POST /sessions/{id}/runs`.
#[derive(Debug, Deserialize)]
pub struct CreateRunRequest {
    /// The user's input for this turn.
    pub input: RunInput,
}

/// `POST /sessions/{id}/runs` — queues a run and stores its user message.
pub async fn create_run(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateRunRequest>,
) -> Result<(StatusCode, Json<RunView>), ApiError> {
    authorize(principal, Action::CreateRun)?;

    if body.input.kind != "text" {
        return Err(ApiError::bad_request(
            "unsupported_input",
            format!("unsupported input type {:?}", body.input.kind),
        ));
    }
    if body.input.text.trim().is_empty() {
        return Err(ApiError::bad_request("empty_input", "input text is empty"));
    }

    let run = state
        .backend
        .create_run(
            principal.tenant_id,
            principal.space_id,
            session_id,
            &body.input.text,
        )
        .await?;

    Ok((StatusCode::CREATED, Json(run)))
}

/// `POST /runs/{id}/cancel` — records a cancellation marker; idempotent.
///
/// The run is read before the marker is written (so an unknown run is a 404 and
/// the caller sees the state it asked to stop) and again afterwards, because
/// the worker may already have observed the marker and flipped the status: the
/// response carries the state the run is actually in, not the snapshot from
/// before the cancellation.
///
/// Cancelling is cooperative and therefore still asynchronous — a run that has
/// not reached the worker yet is returned as `queued`/`streaming` and flips to
/// `cancelled` when the worker picks the marker up. When the second read fails
/// the pre-cancel view is returned unchanged, so a repeated cancel stays
/// idempotent instead of turning into a 404.
pub async fn cancel_run(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(run_id): Path<RunId>,
) -> Result<Json<RunView>, ApiError> {
    authorize(principal, Action::CancelRun)?;

    // 404 when the run does not exist in this tenant.
    let run = state.backend.get_run(principal.tenant_id, run_id).await?;
    state.cancel.mark(run_id).await;

    match state.backend.get_run(principal.tenant_id, run_id).await {
        Ok(cancelled) => Ok(Json(cancelled)),
        Err(err) => {
            tracing::warn!(
                run_id = %run_id,
                error = %err,
                "could not re-read the run after writing the cancellation marker; returning the pre-cancel view"
            );
            Ok(Json(run))
        }
    }
}

/// Query parameters of `GET /runs/{id}/events`.
#[derive(Debug, Default, Deserialize)]
pub struct EventsQuery {
    /// Resume after this sequence number.
    #[serde(default)]
    pub from_seq: Option<i64>,
}

/// `GET /runs/{id}/events` — replays and then tails the run event log as SSE.
pub async fn run_events(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(run_id): Path<RunId>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authorize(principal, Action::ReadSession)?;

    let from_seq = resolve_from_seq(query.from_seq, last_event_id(&headers));

    // Fail before opening the stream when the run is not visible in this
    // tenant, so a bad id is a plain 404 instead of an empty stream.
    state.backend.get_run(principal.tenant_id, run_id).await?;

    let body = event_stream(
        state.backend.clone(),
        state.redis.clone(),
        principal.tenant_id,
        run_id,
        from_seq,
    );

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .header("connection", "keep-alive")
        // Tell reverse proxies not to buffer the stream.
        .header("x-accel-buffering", "no")
        .body(body)
        .map_err(|err| ApiError::internal(format!("could not build the event stream: {err}")))
}

/// Refuses the request unless the caller's role may perform `action`.
fn authorize(principal: Principal, action: Action) -> Result<(), ApiError> {
    if authz::can(principal.role, action) {
        Ok(())
    } else {
        Err(ApiError::forbidden(principal.role, action))
    }
}
