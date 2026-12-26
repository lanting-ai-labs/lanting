//! Gateway state and its storage seam.
//!
//! [`AppState`] carries everything the handlers need: the storage [`Backend`],
//! the dev [`AuthState`], an optional Redis client (used to wake up SSE
//! streams) and the cancellation registry shared with the workers.
//!
//! [`Backend`] is the seam between the handlers and PostgreSQL. The production
//! implementation, [`PgBackend`], opens a `store::Store::begin_tenant`
//! transaction for every call, so every statement runs inside the tenant of the
//! authenticated principal. The trait exists so the HTTP surface — including
//! the SSE replay path — can be tested without a database.

use std::sync::Arc;

use agent::CancelRegistry;
use async_trait::async_trait;
use auth::AuthState;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use store::{EventRow, Store, StoreError, events, messages, runs, sessions};
use types::{Part, Role, RunId, RunStatus, SessionId, SpaceId, TenantId};

/// The model runs are created against when the caller does not choose one.
///
/// M0 has a single default model; per-session and per-project model selection
/// arrives with the provider settings in M1.
pub const DEFAULT_MODEL: &str = "mock-model";

/// A session as the client sees it (`apps/client/src/api.ts` `Session`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    /// Session identifier.
    pub id: SessionId,
    /// Title shown in the sidebar.
    pub title: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// A run as the client sees it (`apps/client/src/api.ts` `Run`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunView {
    /// Run identifier.
    pub id: RunId,
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Lifecycle state.
    pub status: RunStatus,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// The storage operations the gateway needs.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Lists the sessions of one space, newest first.
    async fn list_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SessionView>, StoreError>;

    /// Creates a session in one space.
    async fn create_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        title: &str,
    ) -> Result<SessionView, StoreError>;

    /// Creates a queued run and stores its user message.
    ///
    /// The model the run executes against is chosen by the backend (see
    /// [`PgBackend::with_model`]).
    async fn create_run(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        input: &str,
    ) -> Result<RunView, StoreError>;

    /// Loads one run, hiding runs of other tenants and spaces.
    async fn get_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunView, StoreError>;

    /// Reads the events of a run with `seq >= from_seq`, in sequence order.
    async fn list_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        from_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>, StoreError>;
}

/// [`Backend`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgBackend {
    store: Store,
    model: String,
}

impl PgBackend {
    /// Wraps a [`Store`]; runs are created against [`DEFAULT_MODEL`].
    pub fn new(store: Store) -> Self {
        Self {
            store,
            model: DEFAULT_MODEL.to_owned(),
        }
    }

    /// Uses `model` for newly created runs instead of [`DEFAULT_MODEL`].
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }
}

fn session_view(row: store::SessionRow) -> SessionView {
    SessionView {
        id: row.id,
        title: row.title,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn run_view(row: store::RunRow) -> RunView {
    RunView {
        id: row.id,
        session_id: row.session_id,
        status: row.status,
        created_at: row.created_at,
    }
}

#[async_trait]
impl Backend for PgBackend {
    async fn list_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = sessions::list(&mut tx, Some(space_id), false, sessions::MAX_LIST_LIMIT).await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(session_view).collect())
    }

    async fn create_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        title: &str,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id,
                project_id: None,
                title,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(session_view(row))
    }

    async fn create_run(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        input: &str,
    ) -> Result<RunView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;

        // The session has to exist in the caller's space: a principal may not
        // start a run in a session of another space of the same tenant.
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }

        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id,
                parent_run_id: None,
                model: &self.model,
                budget: None,
            },
        )
        .await?;

        // The user message is stamped with the run id so the worker can tell
        // this turn's input from the history (`agent::split_turn`).
        messages::insert(
            &mut tx,
            messages::NewMessage {
                session_id,
                role: Role::User,
                parts: &[Part::Text {
                    text: input.to_owned(),
                }],
                run_id: Some(run.id),
            },
        )
        .await?;

        tx.commit().await?;

        Ok(run_view(run))
    }

    async fn get_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = runs::get(&mut tx, run_id).await?;
        tx.commit().await?;

        Ok(run_view(row))
    }

    async fn list_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        from_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows =
            events::list_from(&mut tx, run_id, types::EventSeq::new(from_seq), limit).await?;
        tx.commit().await?;

        Ok(rows)
    }
}

/// Everything the HTTP handlers need.
#[derive(Clone)]
pub struct AppState {
    /// Storage operations.
    pub backend: Arc<dyn Backend>,
    /// Dev mode authentication.
    pub auth: AuthState,
    /// Redis client used to wake up SSE streams; `None` falls back to polling.
    pub redis: Option<redis::Client>,
    /// Cancellation markers written by `POST /runs/{id}/cancel`.
    pub cancel: Arc<CancelRegistry>,
}

impl AppState {
    /// Builds the state from its parts.
    pub fn new(
        backend: Arc<dyn Backend>,
        auth: AuthState,
        redis: Option<redis::Client>,
        cancel: Arc<CancelRegistry>,
    ) -> Self {
        Self {
            backend,
            auth,
            redis,
            cancel,
        }
    }
}
