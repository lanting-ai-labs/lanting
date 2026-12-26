//! Gateway state and its storage seam.
//!
//! [`AppState`] carries everything the handlers need: the storage [`Backend`],
//! the dev [`AuthState`], an optional Redis client (used to wake up SSE
//! streams), the cancellation registry shared with the workers and the daily
//! run [`Quota`].
//!
//! [`Backend`] is the seam between the handlers and PostgreSQL. The production
//! implementation, [`PgBackend`], opens a `lanting_store::Store::begin_tenant`
//! transaction for every call, so every statement runs inside the tenant of the
//! authenticated principal. The trait exists so the HTTP surface — including
//! the SSE replay path — can be tested without a database.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use lanting_agent::{CancelRegistry, Quota};
use lanting_auth::AuthState;
use lanting_store::crypto::{Cipher, CryptoError};
use lanting_store::{
    EventRow, Store, StoreError, credentials, events, messages, projects, runs, sessions, usage,
};
use lanting_types::{Part, ProjectId, Role, RunId, RunStatus, SessionId, SpaceId, TenantId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The model runs are created against when the caller does not choose one.
///
/// Every run is created against this single default: the model picker in the
/// client only remembers its choice locally (`ui.model`), and `POST
/// /sessions/{id}/runs` does not accept a `model` yet. Per-session and
/// per-project model selection on the server is deferred to M2, together with
/// the provider settings.
pub const DEFAULT_MODEL: &str = "mock-model";

/// A session as the client sees it (`apps/client/src/api.ts` `Session`).
///
/// The M1 fields (`pinned`, `archived`, `project_id`) are additive: the M0
/// client ignores what it does not know, and the existing fields keep their
/// names and types.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    /// Session identifier.
    pub id: SessionId,
    /// Title shown in the sidebar.
    pub title: String,
    /// Whether the session is pinned.
    pub pinned: bool,
    /// Whether the session is archived.
    pub archived: bool,
    /// Project the session belongs to, when it belongs to one.
    pub project_id: Option<ProjectId>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// A project as the client sees it (`GET /projects`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectView {
    /// Project identifier.
    pub id: ProjectId,
    /// Human readable name.
    pub name: String,
    /// System instructions applied to sessions of the project.
    pub instructions: String,
    /// Default model for runs started in the project.
    pub default_model: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// The usage summary returned by `GET /usage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageView {
    /// Sum of prompt tokens.
    pub input_tokens: i64,
    /// Sum of completion tokens.
    pub output_tokens: i64,
    /// Number of distinct runs recorded in the window.
    pub runs: i64,
}

/// A BYOK credential as the client sees it.
///
/// The API key is never part of this view: the plaintext only ever travels
/// from the client to the gateway in `POST /credentials`, where it is sealed
/// before it reaches the database.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CredentialView {
    /// Credential identifier.
    pub id: Uuid,
    /// Provider the key is for.
    pub provider: String,
    /// Human readable label chosen by the user.
    pub label: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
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

/// Filters of `GET /sessions`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SessionFilter {
    /// Narrows the list to the sessions of one project.
    pub project_id: Option<ProjectId>,
    /// `None` hides archived sessions (the M0 behaviour); `Some(false)` hides
    /// them explicitly; `Some(true)` returns only the archived ones.
    pub archived: Option<bool>,
}

/// A partial update of a session (`PATCH /sessions/{id}`).
///
/// `None` leaves a field untouched; `project_id: Some(None)` detaches the
/// session from its project.
#[derive(Clone, Debug, Default)]
pub struct SessionPatch {
    /// New title.
    pub title: Option<String>,
    /// New pinned flag.
    pub pinned: Option<bool>,
    /// New archived flag.
    pub archived: Option<bool>,
    /// New project.
    pub project_id: Option<Option<ProjectId>>,
}

/// Fields of `POST /projects`.
#[derive(Clone, Debug, Default)]
pub struct NewProjectInput {
    /// Human readable name.
    pub name: String,
    /// System instructions applied to sessions of the project.
    pub instructions: String,
    /// Default model for runs started in the project.
    pub default_model: Option<String>,
}

/// A partial update of a project (`PATCH /projects/{id}`).
///
/// `None` leaves a field untouched; `default_model: Some(None)` clears it.
#[derive(Clone, Debug, Default)]
pub struct ProjectPatch {
    /// New name.
    pub name: Option<String>,
    /// New instructions.
    pub instructions: Option<String>,
    /// New default model.
    pub default_model: Option<Option<String>>,
}

/// The storage operations the gateway needs.
#[async_trait]
pub trait Backend: Send + Sync {
    /// Lists the sessions of one space, most recently updated first.
    async fn list_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: SessionFilter,
    ) -> Result<Vec<SessionView>, StoreError>;

    /// Creates a session in one space.
    async fn create_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        title: &str,
        project_id: Option<ProjectId>,
    ) -> Result<SessionView, StoreError>;

    /// Applies a partial update to a session.
    async fn update_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        patch: SessionPatch,
    ) -> Result<SessionView, StoreError>;

    /// Deletes a session and everything that hangs off it.
    async fn delete_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<(), StoreError>;

    /// Searches the sessions of one space by title.
    ///
    /// `filter.project_id` and `filter.archived` behave exactly as in
    /// [`Backend::list_sessions`]: a search cannot surface archived sessions
    /// (unless asked to) or sessions of another project.
    async fn search_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: SessionFilter,
        query: &str,
    ) -> Result<Vec<SessionView>, StoreError>;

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

    /// Lists the projects of one space, newest first.
    async fn list_projects(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ProjectView>, StoreError>;

    /// Creates a project in one space.
    async fn create_project(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        new: NewProjectInput,
    ) -> Result<ProjectView, StoreError>;

    /// Applies a partial update to a project.
    async fn update_project(
        &self,
        tenant_id: TenantId,
        project_id: ProjectId,
        patch: ProjectPatch,
    ) -> Result<ProjectView, StoreError>;

    /// Deletes a project; its sessions are detached, not deleted.
    async fn delete_project(
        &self,
        tenant_id: TenantId,
        project_id: ProjectId,
    ) -> Result<(), StoreError>;

    /// Counts the distinct runs of one space with `from <= created_at < to`.
    ///
    /// This is the query behind the daily run quota.
    async fn count_runs_between(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<i64, StoreError>;

    /// Sums the token usage of one space over `[from, to)`.
    async fn usage_summary(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<UsageView, StoreError>;

    /// Whether the backend can seal BYOK credentials (`LANTING_MASTER_KEY` is
    /// configured). When it is `false`, `POST /credentials` answers 503
    /// instead of storing a plaintext key.
    fn byok_enabled(&self) -> bool {
        true
    }

    /// Seals `api_key` and stores it as a credential of one space.
    async fn create_credential(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        provider: &str,
        label: &str,
        api_key: &str,
    ) -> Result<CredentialView, StoreError>;

    /// Lists the live credentials of one space, redacted.
    async fn list_credentials(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<CredentialView>, StoreError>;

    /// Revokes a credential.
    async fn revoke_credential(
        &self,
        tenant_id: TenantId,
        credential_id: Uuid,
    ) -> Result<(), StoreError>;
}

/// [`Backend`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgBackend {
    store: Store,
    model: String,
    cipher: Option<Cipher>,
}

impl PgBackend {
    /// Wraps a [`Store`]; runs are created against [`DEFAULT_MODEL`].
    ///
    /// The BYOK master key is read from `LANTING_MASTER_KEY`. A missing or
    /// invalid key disables BYOK (with a log line) instead of failing the
    /// startup of the gateway.
    pub fn new(store: Store) -> Self {
        let cipher = match Cipher::from_env() {
            Ok(cipher) => Some(cipher),
            Err(CryptoError::MissingKey) => {
                tracing::info!(
                    "LANTING_MASTER_KEY is not set; BYOK credentials are disabled and POST /credentials answers 503"
                );
                None
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "LANTING_MASTER_KEY is invalid; BYOK credentials are disabled and POST /credentials answers 503"
                );
                None
            }
        };

        Self {
            store,
            model: DEFAULT_MODEL.to_owned(),
            cipher,
        }
    }

    /// Uses `model` for newly created runs instead of [`DEFAULT_MODEL`].
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Replaces the credential cipher, e.g. with one built from an explicit
    /// key instead of the process environment.
    pub fn with_cipher(mut self, cipher: Option<Cipher>) -> Self {
        self.cipher = cipher;
        self
    }
}

fn session_view(row: lanting_store::SessionRow) -> SessionView {
    SessionView {
        id: row.id,
        title: row.title,
        pinned: row.pinned,
        archived: row.archived,
        project_id: row.project_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn project_view(row: lanting_store::ProjectRow) -> ProjectView {
    ProjectView {
        id: row.id,
        name: row.name,
        instructions: row.instructions,
        default_model: row.default_model,
        created_at: row.created_at,
    }
}

fn credential_view(row: lanting_store::CredentialRow) -> CredentialView {
    CredentialView {
        id: row.id,
        provider: row.provider,
        label: row.label,
        created_at: row.created_at,
    }
}

fn run_view(row: lanting_store::RunRow) -> RunView {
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
        filter: SessionFilter,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = sessions::list(
            &mut tx,
            sessions::SessionFilter {
                space_id: Some(space_id),
                project_id: filter.project_id,
                archived: filter.archived,
                limit: sessions::MAX_LIST_LIMIT,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(session_view).collect())
    }

    async fn create_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        title: &str,
        project_id: Option<ProjectId>,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id,
                project_id,
                title,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(session_view(row))
    }

    async fn update_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        patch: SessionPatch,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = sessions::update(
            &mut tx,
            session_id,
            sessions::SessionUpdate {
                title: patch.title.as_deref(),
                pinned: patch.pinned,
                archived: patch.archived,
                project_id: patch.project_id,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(session_view(row))
    }

    async fn delete_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        sessions::delete(&mut tx, session_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn search_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: SessionFilter,
        query: &str,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = sessions::search(
            &mut tx,
            Some(space_id),
            filter.project_id,
            filter.archived,
            query,
            sessions::MAX_LIST_LIMIT,
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(session_view).collect())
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
        // this turn's input from the history (`lanting_agent::split_turn`).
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
        let rows = events::list_from(
            &mut tx,
            run_id,
            lanting_types::EventSeq::new(from_seq),
            limit,
        )
        .await?;
        tx.commit().await?;

        Ok(rows)
    }

    async fn list_projects(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ProjectView>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = projects::list(&mut tx, Some(space_id), projects::MAX_LIST_LIMIT).await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(project_view).collect())
    }

    async fn create_project(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        new: NewProjectInput,
    ) -> Result<ProjectView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = projects::create(
            &mut tx,
            projects::NewProject {
                space_id,
                name: &new.name,
                instructions: &new.instructions,
                default_model: new.default_model.as_deref(),
            },
        )
        .await?;
        tx.commit().await?;

        Ok(project_view(row))
    }

    async fn update_project(
        &self,
        tenant_id: TenantId,
        project_id: ProjectId,
        patch: ProjectPatch,
    ) -> Result<ProjectView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = projects::update(
            &mut tx,
            project_id,
            projects::ProjectUpdate {
                name: patch.name,
                instructions: patch.instructions,
                default_model: patch.default_model,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(project_view(row))
    }

    async fn delete_project(
        &self,
        tenant_id: TenantId,
        project_id: ProjectId,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        projects::delete(&mut tx, project_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn count_runs_between(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let runs = usage::count_runs(&mut tx, space_id, from, to).await?;
        tx.commit().await?;

        Ok(runs)
    }

    async fn usage_summary(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<UsageView, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let summary = usage::sum_by_space(&mut tx, space_id, from, to).await?;
        tx.commit().await?;

        Ok(UsageView {
            input_tokens: summary.input_tokens,
            output_tokens: summary.output_tokens,
            runs: summary.runs,
        })
    }

    fn byok_enabled(&self) -> bool {
        self.cipher.is_some()
    }

    async fn create_credential(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        provider: &str,
        label: &str,
        api_key: &str,
    ) -> Result<CredentialView, StoreError> {
        // The handler refuses the request when `byok_enabled` is false, so a
        // missing cipher here is a defensive error, never a plaintext write.
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            StoreError::Conflict("BYOK is disabled: LANTING_MASTER_KEY is not set".to_owned())
        })?;

        let (ciphertext, nonce) = cipher
            .encrypt(api_key.as_bytes())
            .map_err(|err| StoreError::Conflict(err.to_string()))?;

        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = credentials::insert(
            &mut tx,
            credentials::NewCredential {
                space_id,
                provider,
                label,
                ciphertext: &ciphertext,
                nonce: &nonce,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(credential_view(row))
    }

    async fn list_credentials(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<CredentialView>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = credentials::list_redacted(&mut tx, Some(space_id), credentials::MAX_LIST_LIMIT)
            .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(credential_view).collect())
    }

    async fn revoke_credential(
        &self,
        tenant_id: TenantId,
        credential_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        credentials::revoke(&mut tx, credential_id).await?;
        tx.commit().await?;

        Ok(())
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
    /// Daily run quota (`LANTING_QUOTA_MAX_RUNS_PER_DAY`); unlimited by default.
    pub quota: Quota,
}

impl AppState {
    /// Builds the state from its parts; the quota starts unlimited.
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
            quota: Quota::unlimited(),
        }
    }

    /// Sets the daily run quota enforced by `POST /sessions/{id}/runs`.
    pub fn with_quota(mut self, quota: Quota) -> Self {
        self.quota = quota;
        self
    }
}
