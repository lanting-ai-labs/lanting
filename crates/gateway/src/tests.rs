//! Gateway tests that do not need a database: the router is built on an
//! in-memory [`Backend`] so the auth, authz and SSE paths can be exercised end
//! to end.

use std::sync::Arc;
use std::sync::Mutex;

use agent::CancelRegistry;
use async_trait::async_trait;
use auth::{AuthConfig, AuthState, GeneratedIds};
use authz::Role;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use store::{EventRow, StoreError};
use tower::ServiceExt;
use types::{
    EventSeq, MessageId, RunEventKind, RunId, RunStatus, SessionId, SpaceId, TenantId, UserId,
};
use uuid::Uuid;

use super::*;

const TOKEN: &str = "dev-token";

fn timestamp() -> DateTime<Utc> {
    DateTime::from_timestamp(1_700_000_000, 0).unwrap()
}

fn tenant_id() -> TenantId {
    TenantId::new(Uuid::from_u128(0x0a))
}

fn space_id() -> SpaceId {
    SpaceId::new(Uuid::from_u128(0x0b))
}

fn session_id() -> SessionId {
    SessionId::new(Uuid::from_u128(0x0c))
}

fn run_id() -> RunId {
    RunId::new(Uuid::from_u128(0x0d))
}

fn auth_state(role: Role) -> AuthState {
    AuthState::new(AuthConfig {
        token: TOKEN.to_owned(),
        tenant_id: tenant_id(),
        space_id: space_id(),
        user_id: UserId::new(Uuid::from_u128(0x0e)),
        role,
        generated: GeneratedIds::default(),
    })
}

/// In-memory [`Backend`] recording what the handlers asked for.
#[derive(Default)]
struct MockBackend {
    sessions: Mutex<Vec<SessionView>>,
    runs: Mutex<Vec<RunView>>,
    events: Mutex<Vec<EventRow>>,
    /// When set, `get_run` reports a run as cancelled once its marker is
    /// present — the stand-in for a worker that has observed the marker.
    observer: Option<Arc<CancelRegistry>>,
    /// When set, only this many `get_run` calls succeed before the run
    /// disappears, so the cancel handler's re-read can be made to fail.
    reads_left: Mutex<Option<usize>>,
}

impl MockBackend {
    fn with_session(self, id: SessionId) -> Self {
        self.sessions.lock().unwrap().push(SessionView {
            id,
            title: "seeded".to_owned(),
            created_at: timestamp(),
            updated_at: timestamp(),
        });
        self
    }

    fn with_run(self, id: RunId, session_id: SessionId) -> Self {
        self.runs.lock().unwrap().push(RunView {
            id,
            session_id,
            status: RunStatus::Queued,
            created_at: timestamp(),
        });
        self
    }

    /// Makes `get_run` follow the cancellation markers of `observer`.
    fn observing(self, observer: Arc<CancelRegistry>) -> Self {
        Self {
            observer: Some(observer),
            ..self
        }
    }

    /// Lets the next `reads` calls to `get_run` succeed and fails the rest.
    fn failing_after_reads(self, reads: usize) -> Self {
        Self {
            reads_left: Mutex::new(Some(reads)),
            ..self
        }
    }

    fn with_event(self, run_id: RunId, seq: i64, kind: RunEventKind) -> Self {
        let payload = serde_json::to_value(&kind).unwrap();
        let tag = payload["type"].as_str().unwrap().to_owned();
        self.events.lock().unwrap().push(EventRow {
            id: seq,
            tenant_id: tenant_id(),
            run_id,
            seq: EventSeq::new(seq),
            kind: tag,
            payload,
            created_at: timestamp(),
        });
        self
    }
}

#[async_trait]
impl Backend for MockBackend {
    async fn list_sessions(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
    ) -> Result<Vec<SessionView>, StoreError> {
        Ok(self.sessions.lock().unwrap().clone())
    }

    async fn create_session(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        title: &str,
    ) -> Result<SessionView, StoreError> {
        let view = SessionView {
            id: session_id(),
            title: title.to_owned(),
            created_at: timestamp(),
            updated_at: timestamp(),
        };
        self.sessions.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn create_run(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        session_id: SessionId,
        _input: &str,
    ) -> Result<RunView, StoreError> {
        let view = RunView {
            id: run_id(),
            session_id,
            status: RunStatus::Queued,
            created_at: timestamp(),
        };
        self.runs.lock().unwrap().push(view.clone());
        Ok(view)
    }

    async fn get_run(&self, _tenant_id: TenantId, run_id: RunId) -> Result<RunView, StoreError> {
        {
            let mut reads_left = self.reads_left.lock().unwrap();
            if let Some(left) = *reads_left {
                if left == 0 {
                    return Err(StoreError::not_found("run", run_id));
                }
                *reads_left = Some(left - 1);
            }
        }

        let mut runs = self.runs.lock().unwrap();
        let run = runs
            .iter_mut()
            .find(|run| run.id == run_id)
            .ok_or_else(|| StoreError::not_found("run", run_id))?;
        if let Some(observer) = &self.observer
            && observer.is_marked_locally(run_id)
        {
            run.status = RunStatus::Cancelled;
        }
        Ok(run.clone())
    }

    async fn list_events(
        &self,
        _tenant_id: TenantId,
        run_id: RunId,
        from_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut rows: Vec<EventRow> = self
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|row| row.run_id == run_id && row.seq.into_inner() >= from_seq)
            .cloned()
            .collect();
        rows.sort_by_key(|row| row.seq.into_inner());
        rows.truncate(limit.max(0) as usize);
        Ok(rows)
    }
}

fn state(role: Role, backend: MockBackend) -> (AppState, Arc<CancelRegistry>) {
    let cancel = Arc::new(CancelRegistry::memory());
    let state = AppState::new(Arc::new(backend), auth_state(role), None, cancel.clone());
    (state, cancel)
}

fn router(role: Role, backend: MockBackend) -> Router {
    build_router(state(role, backend).0)
}

fn request(method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn the_route_table_builds_and_healthz_needs_no_token() {
    let response = router(Role::Viewer, MockBackend::default())
        .oneshot(request("GET", "/healthz", None, None))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await, json!({ "status": "ok" }));
}

#[tokio::test]
async fn a_missing_or_wrong_token_is_401() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request("GET", "/sessions", None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(response).await["code"], json!("unauthorized"));

    let response = app
        .oneshot(request("GET", "/sessions", Some("wrong-token"), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(response).await["code"], json!("unauthorized"));
}

#[tokio::test]
async fn a_viewer_may_read_but_not_create() {
    let app = router(
        Role::Viewer,
        MockBackend::default().with_session(session_id()),
    );

    let response = app
        .clone()
        .oneshot(request("GET", "/sessions", Some(TOKEN), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let sessions = body_json(response).await;
    assert_eq!(sessions.as_array().unwrap().len(), 1);
    assert_eq!(sessions[0]["id"], json!(session_id().to_string()));
    assert_eq!(sessions[0]["title"], json!("seeded"));

    let response = app
        .oneshot(request("POST", "/sessions", Some(TOKEN), Some(json!({}))))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let error = body_json(response).await;
    assert_eq!(error["code"], json!("forbidden"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("create_session")
    );
}

#[tokio::test]
async fn a_viewer_may_not_cancel_a_run() {
    let run = run_id();
    let app = router(
        Role::Viewer,
        MockBackend::default().with_run(run, session_id()),
    );

    let response = app
        .oneshot(request(
            "POST",
            &format!("/runs/{run}/cancel"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_member_creates_a_session_and_a_run() {
    let app = router(Role::Member, MockBackend::default());

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/sessions",
            Some(TOKEN),
            Some(json!({ "title": "hello" })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let session = body_json(response).await;
    assert_eq!(session["title"], json!("hello"));
    assert!(session["id"].is_string());
    assert!(session["created_at"].is_string());
    assert!(session["updated_at"].is_string());

    let session = session_id();
    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "text", "text": "hello there" } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let run = body_json(response).await;
    assert_eq!(run["session_id"], json!(session.to_string()));
    assert_eq!(run["status"], json!("queued"));
    assert!(run["id"].is_string());
    assert!(run["created_at"].is_string());
}

#[tokio::test]
async fn a_session_without_a_title_gets_an_empty_one() {
    let app = router(Role::Owner, MockBackend::default());

    let response = app
        .oneshot(request("POST", "/sessions", Some(TOKEN), Some(json!({}))))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(body_json(response).await["title"], json!(""));
}

#[tokio::test]
async fn an_unusable_run_input_is_400() {
    let app = router(Role::Owner, MockBackend::default());
    let session = session_id();

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "text", "text": "   " } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], json!("empty_input"));

    let response = app
        .oneshot(request(
            "POST",
            &format!("/sessions/{session}/runs"),
            Some(TOKEN),
            Some(json!({ "input": { "type": "image", "text": "x" } })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        json!("unsupported_input")
    );
}

#[tokio::test]
async fn cancelling_a_run_marks_it_and_returns_the_run() {
    let run = run_id();
    let (app_state, cancel) = state(
        Role::Owner,
        MockBackend::default().with_run(run, session_id()),
    );
    let app = build_router(app_state);

    let response = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/runs/{run}/cancel"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["id"], json!(run.to_string()));
    assert!(cancel.is_marked_locally(run));

    // Cancelling twice is fine (idempotent).
    let response = app
        .oneshot(request(
            "POST",
            &format!("/runs/{run}/cancel"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // An unknown run is a plain 404.
    let unknown = RunId::new(Uuid::from_u128(0xdead));
    let response = router(
        Role::Owner,
        MockBackend::default().with_run(run, session_id()),
    )
    .oneshot(request(
        "POST",
        &format!("/runs/{unknown}/cancel"),
        Some(TOKEN),
        Some(json!({})),
    ))
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cancelling_a_run_returns_the_status_the_marker_produced() {
    let run = run_id();
    let cancel = Arc::new(CancelRegistry::memory());
    let backend = MockBackend::default()
        .with_run(run, session_id())
        .observing(cancel.clone());
    let app = build_router(AppState::new(
        Arc::new(backend),
        auth_state(Role::Owner),
        None,
        cancel.clone(),
    ));

    let response = app
        .oneshot(request(
            "POST",
            &format!("/runs/{run}/cancel"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    // The body is the run as it is after the marker landed, not the queued
    // snapshot the handler read before writing it.
    let body = body_json(response).await;
    assert_eq!(body["id"], json!(run.to_string()));
    assert_eq!(body["status"], json!("cancelled"));
    assert!(cancel.is_marked_locally(run));
}

#[tokio::test]
async fn cancelling_a_run_falls_back_to_the_first_read_when_the_second_fails() {
    let run = run_id();
    let backend = MockBackend::default()
        .with_run(run, session_id())
        .failing_after_reads(1);
    let app = router(Role::Owner, backend);

    let response = app
        .oneshot(request(
            "POST",
            &format!("/runs/{run}/cancel"),
            Some(TOKEN),
            Some(json!({})),
        ))
        .await
        .unwrap();

    // Still an idempotent 200 with the pre-cancel view instead of a 404.
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["id"], json!(run.to_string()));
    assert_eq!(body["status"], json!("queued"));
}

fn completed_run_backend() -> MockBackend {
    MockBackend::default()
        .with_run(run_id(), session_id())
        .with_event(
            run_id(),
            1,
            RunEventKind::RunStarted {
                model: "mock-model".to_owned(),
            },
        )
        .with_event(
            run_id(),
            2,
            RunEventKind::MessageDelta {
                text: "hello".to_owned(),
            },
        )
        .with_event(
            run_id(),
            3,
            RunEventKind::RunCompleted {
                message_id: MessageId::new(Uuid::from_u128(0x55)),
            },
        )
}

#[tokio::test]
async fn the_event_stream_replays_history_and_ends_on_a_terminal_event() {
    let app = router(Role::Viewer, completed_run_backend());

    let response = app
        .oneshot(request(
            "GET",
            &format!("/runs/{}/events?from_seq=0", run_id()),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "text/event-stream"
    );

    let body = body_text(response).await;
    let frames: Vec<&str> = body.split("\n\n").filter(|f| !f.is_empty()).collect();
    assert_eq!(frames.len(), 3, "body was {body:?}");

    // The whole wire format, pinned: `id:` is the seq, `event:` is the dot
    // named event, `data:` is the `types::RunEvent` envelope that
    // `normalizeRunEvent` in `apps/client/src/sse.ts` accepts.
    assert_eq!(
        body,
        concat!(
            "id: 1\nevent: run.started\ndata: ",
            r#"{"run_id":"00000000-0000-0000-0000-00000000000d","seq":1,"kind":{"type":"run_started","model":"mock-model"},"created_at":"2023-11-14T22:13:20Z"}"#,
            "\n\n",
            "id: 2\nevent: message.delta\ndata: ",
            r#"{"run_id":"00000000-0000-0000-0000-00000000000d","seq":2,"kind":{"type":"message_delta","text":"hello"},"created_at":"2023-11-14T22:13:20Z"}"#,
            "\n\n",
            "id: 3\nevent: run.completed\ndata: ",
            r#"{"run_id":"00000000-0000-0000-0000-00000000000d","seq":3,"kind":{"type":"run_completed","message_id":"00000000-0000-0000-0000-000000000055"},"created_at":"2023-11-14T22:13:20Z"}"#,
            "\n\n",
        )
    );
}

#[tokio::test]
async fn the_event_stream_resumes_from_the_larger_cursor() {
    let app = router(Role::Viewer, completed_run_backend());

    // `Last-Event-ID` wins over a smaller `from_seq`.
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/runs/{}/events?from_seq=0", run_id()))
                .header("authorization", format!("Bearer {TOKEN}"))
                .header("last-event-id", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = body_text(response).await;
    assert!(!body.contains("id: 1\n"), "body was {body:?}");
    assert!(body.contains("id: 2\nevent: message.delta"));
    assert!(body.contains("id: 3\nevent: run.completed"));

    // A larger `from_seq` wins over the header.
    let response = router(Role::Viewer, completed_run_backend())
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/runs/{}/events?from_seq=2", run_id()))
                .header("authorization", format!("Bearer {TOKEN}"))
                .header("last-event-id", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = body_text(response).await;
    assert!(!body.contains("id: 2\n"));
    assert!(body.contains("id: 3\nevent: run.completed"));
}

#[tokio::test]
async fn the_event_stream_is_guarded_by_auth_and_existence() {
    let app = router(Role::Viewer, completed_run_backend());

    let response = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/runs/{}/events", run_id()),
            None,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let unknown = RunId::new(Uuid::from_u128(0xdead));
    let response = app
        .oneshot(request(
            "GET",
            &format!("/runs/{unknown}/events"),
            Some(TOKEN),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
