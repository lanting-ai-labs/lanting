//! The HTTP handlers of the gateway.
//!
//! The paths, request bodies and response fields follow
//! `apps/client/src/api.ts` and `apps/client/src/sse.ts` exactly, so the NSH
//! client works without a translation layer:
//!
//! | Method | Path | Body | Response |
//! | --- | --- | --- | --- |
//! | `GET` | `/healthz` | — | `{"status":"ok"}` |
//! | `GET` | `/projects` | — | `Project[]` |
//! | `POST` | `/projects` | `{ "name", "instructions"?, "default_model"? }` | `Project` |
//! | `PATCH` | `/projects/{id}` | same fields, any subset | `Project` |
//! | `DELETE` | `/projects/{id}` | — | `204` |
//! | `GET` | `/sessions?project_id=&archived=` | — | `Session[]` |
//! | `POST` | `/sessions` | `{ "title"?, "project_id"? }` | `Session` |
//! | `PATCH` | `/sessions/{id}` | `{ "title"?, "pinned"?, "archived"?, "project_id"? }` | `Session` |
//! | `DELETE` | `/sessions/{id}` | — | `204` |
//! | `GET` | `/sessions/{id}/draft` | — | `SessionDraft` |
//! | `PUT` | `/sessions/{id}/draft` | `{ "text" }` | `SessionDraft` |
//! | `GET` | `/sessions/search?q=&project_id=&archived=` | — | `Session[]` |
//! | `POST` | `/sessions/{id}/runs` | `{ "input": { "type": "text", "text": string } }` | `Run` |
//! | `POST` | `/runs/{id}/cancel` | — | `Run` |
//! | `GET` | `/runs/{id}/events?from_seq=N` | — | `text/event-stream` |
//! | `GET` | `/runs/{id}/approvals` | — | `Approval[]` |
//! | `POST` | `/approvals/{id}` | `{ "decision": "approved" \\| "denied" }` | `Approval` |
//! | `GET` | `/models` | — | `ModelInfo[]` |
//! | `GET` | `/usage?from=&to=` | — | `{input_tokens, output_tokens, runs}` |
//! | `POST` | `/credentials` | `{ "provider", "label", "api_key" }` | `Credential` |
//! | `GET` | `/credentials` | — | `Credential[]` (redacted) |
//! | `DELETE` | `/credentials/{id}` | — | `204` |
//! | `GET` | `/collections` | — | `Collection[]` |
//! | `POST` | `/collections` | `{ "name" }` | `Collection` |
//! | `DELETE` | `/collections/{id}` | — | `204` |
//! | `GET` | `/documents?collection_id=` | — | `Document[]` |
//! | `POST` | `/documents` | `{ "collection_id"?, "name", "mime", "content" }` | `Document` |
//! | `POST` | `/documents/uploads` | `{ "name", "mime", "byte_size"? }` | presigned upload |
//! | `DELETE` | `/documents/{id}` | — | `204` |
//! | `GET` | `/knowledge/search?q=&collection_id=&top_k=` | — | `SearchHit[]` |
//! | `GET` | `/chunks/{id}` | — | `Citation` |
//! | `GET` | `/memories` | — | `Memory[]` |
//! | `POST` | `/memories` | `{scope, content, pinned?, project_id?}` | `Memory` |
//! | `PATCH` | `/memories/{id}` | `{content?, pinned?}` | `Memory` |
//! | `DELETE` | `/memories/{id}` | — | `204` |
//! | `GET` | `/agents` | — | `Agent[]` |
//! | `POST` | `/agents` | `{name, system_prompt?, model, tools?, skills?, budget?}` | `Agent` |
//! | `DELETE` | `/agents/{id}` | — | `204` |
//! | `GET` | `/computers` | — | `Computer[]` |
//! | `POST` | `/computers` | `{ "name"?, "image"?, "cpu_limit"?, "memory_mb"? }` | `Computer` |
//! | `GET` | `/computers/{id}` | — | `Computer` |
//! | `DELETE` | `/computers/{id}` | — | `204` |
//! | `GET` | `/computers/{id}/terminal` | `?token=` or bearer header | WebSocket upgrade |
//! | `POST` | `/computers/{id}/exec` | `{ "command", "cwd"?, "timeout_ms"? }` | `ExecResponse` |
//! | `GET` | `/computers/{id}/fs?path=` | — | `FsListing` |
//! | `GET` | `/computers/{id}/fs/read?path=` | — | `FsContent` |
//! | `PUT` | `/computers/{id}/fs/write` | `{ "path", "content" }` | `204` |
//!
//! Every handler except `/healthz` takes the [`Auth`] extractor and checks
//! `lanting_authz::can` before touching storage.
//!
//! The `Session` response is the M0 shape with `pinned`, `archived` and
//! `project_id` added; `id`, `title`, `created_at` and `updated_at` keep their
//! names and types, so the existing client keeps working unchanged.

use std::collections::BTreeMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use lanting_agent::Quota;
use lanting_auth::{
    Auth, AuthError, IdentityAuth, Principal, SamlLoginAction, SamlSessionIdentity,
};
use lanting_authz::{Action, Role};
use lanting_computer::{
    ComputerState, CreateComputer, DEFAULT_CPU_LIMIT, DEFAULT_IMAGE, DEFAULT_MEMORY_MB,
    DEFAULT_NAME,
};
use lanting_computerd::browser::{BrowserRequest, BrowserResponse};
use lanting_computerd::ops::{ExecRequest, ExecResponse, FsContent, FsListing, FsWriteRequest};
use lanting_knowledge::{DEFAULT_PRESIGN_TTL, DEFAULT_TOP_K, MAX_TOP_K};
use lanting_store::{
    AgentId, AgentListingId, ApprovalId, ApprovalStatus, CollectionId, ComputerId, DocumentId,
    McpServerId, SkillId, UserFileId,
    agent_actions::{AgentActionAuthType, AgentActionParameter},
    integrations, local_auth, memberships, space_config, workspace_plugins,
};
use lanting_types::{
    Message, MessageId, Part, ProjectId, Role as MessageRole, RunId, SessionId, SpaceId, TenantId,
    UserId,
};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agent_builder::AgentDraftView;
use crate::builder_profile::{normalize_builder_website, normalize_domain};
use crate::error::ApiError;
use crate::github::{GitHubConnectionView, normalize_github_base_url};
use crate::gitlab::{GitLabConnectionView, normalize_gitlab_base_url};
use crate::mcp_oauth::McpOAuthStartInput;
use crate::network_policy::normalize_ip_allowlist;
use crate::predictions::PredictionView;
use crate::speech::{AudioTranscriptionInput, SpeechClip, normalize_speech_input};
use crate::sse::{event_stream, last_event_id, resolve_from_seq};
use crate::state::{
    AGENT_STORE_CATEGORIES, ActivityView, AgentActionInput, AgentHookInput, AgentHookView,
    AgentPatch, AgentShareView, AgentStoreAnalyticsView, AgentStoreFilter, AgentStoreListingView,
    AgentStoreSort, AgentVersionView, AgentView, AppState, ApprovalView, ArtifactCommentView,
    ArtifactExportView, ArtifactPatch, ArtifactShareView, ArtifactVersionView, ArtifactView,
    AuditEventView, AuditWebhookView, BuilderProfileView, CitationView, CollectionView,
    ComplianceExportView, ComplianceSearchFilter, ComputerView, CreatedAgentShareView,
    CreatedArtifactShareView, CreatedInvitationView, CreatedProjectShareView,
    CreatedSessionShareView, CreatedTaskShareView, CreatedTaskWebhookView, CredentialView,
    DocumentView, EnvironmentProfileInput, EnvironmentProfileView, EnvironmentSecretView,
    FileExportInput, FileExportView, GoalInputView, GoalView, ImportChat, ImportMessage,
    ImportMessageRole, ImportScanSessionView, ImportedArtifactShareView, InvitationView,
    KnowledgeSearchRequest, LockedChatPinView, LockedChatUnlockView, McpServerPatchInput,
    McpServerView, MeView, MediaItemView, MemberView, MembershipView, MemoryPatch, MemoryView,
    MessageAuthorView, MessageFeedbackView, ModelConfigModel, ModelConfigPatchInput,
    ModelConfigView, ModelView, MyPublicProfileView, NewAgentInput, NewArtifactInput,
    NewDocumentInput, NewMcpServerInput, NewMemoryInput, NewModelConfigInput, NewProjectInput,
    NewSkillInput, NewTaskInput, NewUserFileInput, NotificationView, PatView, PlanGoalView,
    PlanInputView, PlanView, ProjectMemberView, ProjectPatch, ProjectShareView, ProjectView,
    PromptView, PublicAgentShareView, PublicArtifactShareView, PublicProfileView,
    PublicProjectShareView, PublicSessionShareView, PublicSiteView, PublicTaskShareView,
    PublishSiteInput, PulseDigestView, RunOptions, RunTreeNodeView, RunView, SamlAuthRequestInput,
    SamlLoginCompletion, ScheduledTaskView, SearchHitView, ServiceAccountTokenView,
    ServiceAccountView, SessionBranchView, SessionBulkAction, SessionBulkInput,
    SessionBulkResultView, SessionDraftView, SessionExportData, SessionFamilyView, SessionFilter,
    SessionParticipantView, SessionPatch, SessionReadCursorView, SessionShareView,
    SessionTurnPageView, SessionView, SiteView, SkillPatchInput, SkillView, SpaceSettingsView,
    SpaceView, TaskPatch, TaskShareView, TaskWebhookView, TeamConfigView, UsageBreakdownView,
    UsageView, UserFileView, WorkspaceDomainView, WorkspaceImportBundle, WorkspaceImportInput,
    WorkspaceImportPreview, WorkspaceImportResult, WorkspacePluginView, WorkspaceSearchView,
    mcp_server_view, skill_view, space_view, workspace_plugin_view,
};

/// Maximum length of one per-session composer draft.
pub const MAX_SESSION_DRAFT_CHARS: usize = 65_536;
const MIN_EGRESS_POLICY_SECRET_BYTES: usize = 32;

/// `GET /healthz` — liveness probe, deliberately unauthenticated.
pub async fn healthz() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

/// `GET /readyz` — verifies the database dependency before receiving traffic.
pub async fn readyz(State(state): State<AppState>) -> Result<Json<serde_json::Value>, ApiError> {
    state.backend.ready().await?;
    Ok(Json(serde_json::json!({ "status": "ready" })))
}

/// Public, non-secret OIDC configuration consumed by the NSH client.
#[derive(Clone, Debug, Serialize)]
pub struct AuthConfigView {
    /// `oidc`, `saml`, `password`, or `dev`.
    pub mode: &'static str,
    /// Whether platform email/password login is available in addition to SSO.
    pub password_login: bool,
    /// Public OIDC settings when enabled.
    pub oidc: Option<lanting_auth::PublicOidcConfig>,
    /// Public SAML endpoints when enabled.
    pub saml: Option<lanting_auth::PublicSamlConfig>,
    /// Product feature switches for the NSH client.
    pub features: FeatureFlagsView,
}

/// Non-secret feature switches exposed to clients.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct FeatureFlagsView {
    /// Whether experimental computer and agent-team surfaces are enabled.
    pub experimental: bool,
}

/// `GET /auth/config` — unauthenticated client bootstrap configuration.
pub async fn auth_config(State(state): State<AppState>) -> Json<AuthConfigView> {
    let oidc = state.auth.public_oidc();
    let saml = state.auth.public_saml();
    Json(AuthConfigView {
        mode: if oidc.is_some() {
            "oidc"
        } else if saml.is_some() {
            "saml"
        } else if lanting_auth::local_auth_enabled() {
            "password"
        } else {
            "dev"
        },
        password_login: lanting_auth::local_auth_enabled(),
        oidc,
        saml,
        features: FeatureFlagsView {
            experimental: experimental_features_enabled(),
        },
    })
}

/// Request body of `POST /auth/password/login`.
#[derive(Debug, Deserialize)]
pub struct PasswordLoginRequest {
    pub email: String,
    pub password: String,
}

/// Response of `POST /auth/password/login`.
#[derive(Debug, Serialize)]
pub struct PasswordLoginView {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: i64,
    pub user_id: UserId,
    pub email: String,
    pub display_name: String,
    pub tenant_id: TenantId,
    pub must_change_password: bool,
    pub setup_completed: bool,
}

/// `POST /auth/password/login` — self-hosted administrator password login.
pub async fn password_login(
    State(state): State<AppState>,
    Json(body): Json<PasswordLoginRequest>,
) -> Result<Json<PasswordLoginView>, ApiError> {
    if !lanting_auth::local_auth_enabled() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "password authentication is not enabled",
        ));
    }
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_unavailable",
            "password authentication is not configured",
        )
    })?;
    let Some(login) = local_auth::login(store, &body.email, &body.password).await? else {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "invalid email or password",
        ));
    };
    let expires_in = (login.expires_at - Utc::now()).num_seconds().max(0);
    Ok(Json(PasswordLoginView {
        access_token: login.token,
        token_type: "Bearer",
        expires_in,
        user_id: login.user_id,
        email: login.email,
        display_name: login.display_name,
        tenant_id: login.tenant_id,
        must_change_password: login.must_change_password,
        setup_completed: login.setup_completed,
    }))
}

/// Request body of `POST /auth/password/change`.
#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// Local onboarding status returned after a password change.
#[derive(Debug, Serialize)]
pub struct PasswordStatusView {
    pub must_change_password: bool,
    pub setup_completed: bool,
}

/// `POST /auth/password/change` — changes the initial local password.
pub async fn change_password(
    State(state): State<AppState>,
    IdentityAuth(identity): IdentityAuth,
    Json(body): Json<ChangePasswordRequest>,
) -> Result<Json<PasswordStatusView>, ApiError> {
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_unavailable",
            "password authentication is not configured",
        )
    })?;
    local_auth::change_password(
        store,
        identity.user_id,
        &body.current_password,
        &body.new_password,
    )
    .await?;
    let mut tx = store.begin_tenant(identity.tenant_id).await?;
    let status = local_auth::get_status(&mut tx, identity.user_id).await?;
    tx.commit().await?;
    Ok(Json(PasswordStatusView {
        must_change_password: status.must_change_password,
        setup_completed: status.setup_completed,
    }))
}

/// Request body of `POST /auth/setup`.
#[derive(Debug, Deserialize)]
pub struct InitialSetupRequest {
    pub workspace_name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    #[serde(default)]
    pub workspace_instructions: Option<String>,
}

/// `POST /auth/setup` — completes the first-login workspace initialization.
pub async fn complete_initial_setup(
    State(state): State<AppState>,
    IdentityAuth(identity): IdentityAuth,
    Json(body): Json<InitialSetupRequest>,
) -> Result<Json<MeView>, ApiError> {
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_unavailable",
            "workspace setup is not configured",
        )
    })?;
    let (default_model, allowed_models) = validate_space_models(
        body.default_model.as_deref(),
        body.allowed_models.as_deref(),
    )?;
    let instructions = validate_workspace_instructions(body.workspace_instructions.as_deref())?;
    let space_id = local_auth::primary_space(store, identity.tenant_id, identity.user_id)
        .await?
        .ok_or_else(|| ApiError::not_found("no workspace is available for this administrator"))?;
    local_auth::complete_setup(
        store,
        identity.tenant_id,
        space_id,
        identity.user_id,
        &body.workspace_name,
        body.description.as_deref().unwrap_or_default(),
        default_model.as_deref(),
        allowed_models.as_deref(),
        instructions.as_deref(),
    )
    .await?;
    Ok(Json(state.backend.me(&identity).await?))
}

/// `GET /auth/saml/metadata` — SAML 2.0 Service Provider metadata.
pub async fn saml_metadata(State(state): State<AppState>) -> Result<Response, ApiError> {
    let metadata = state.auth.saml_runtime()?.metadata_xml()?;
    Ok((
        [
            (CONTENT_TYPE, "application/samlmetadata+xml; charset=utf-8"),
            (CACHE_CONTROL, "public, max-age=300"),
        ],
        metadata,
    )
        .into_response())
}

/// Query of `GET /auth/saml/login`.
#[derive(Debug, Deserialize)]
pub struct SamlLoginQuery {
    /// Client callback URL.
    pub redirect_uri: String,
    /// Opaque client-side state value.
    pub state: String,
}

fn valid_saml_state(state: &str) -> bool {
    (16..=256).contains(&state.len())
        && state
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

fn valid_saml_redirect_uri(uri: &str, headers: &HeaderMap) -> Result<(), ApiError> {
    if uri == "lanting://auth/callback" {
        return Ok(());
    }
    if let Ok(parsed) = url::Url::parse(uri)
        && parsed.scheme() == "http"
        && parsed.path() == "/callback"
        && parsed.port().is_some()
        && matches!(parsed.host_str(), Some("127.0.0.1" | "::1"))
    {
        return Ok(());
    }
    let Ok(web_callback) = oauth_redirect_uri(headers, "/auth/callback") else {
        return Err(ApiError::bad_request(
            "invalid_saml_redirect_uri",
            "SAML redirect_uri must be the Lanting web callback, lanting://auth/callback, or a loopback callback",
        ));
    };
    if uri == web_callback {
        return Ok(());
    }
    Err(ApiError::bad_request(
        "invalid_saml_redirect_uri",
        "SAML redirect_uri must be the Lanting web callback, lanting://auth/callback, or a loopback callback",
    ))
}

/// `GET /auth/saml/login` — starts SP-initiated SAML SSO.
pub async fn saml_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SamlLoginQuery>,
) -> Result<Response, ApiError> {
    if !valid_saml_state(&query.state) {
        return Err(ApiError::bad_request(
            "invalid_saml_state",
            "SAML state must be 16..=256 URL-safe characters",
        ));
    }
    valid_saml_redirect_uri(&query.redirect_uri, &headers)?;
    let runtime = state.auth.saml_runtime()?;
    let start = runtime.start_login()?;
    let tenant_id = state
        .auth
        .config()
        .saml
        .as_ref()
        .ok_or(AuthError::Misconfigured)?
        .default_tenant_id;
    state
        .backend
        .create_saml_auth_request(SamlAuthRequestInput {
            tenant_id,
            relay_state: start.relay_state,
            request_id: start.request_id,
            redirect_uri: query.redirect_uri,
            client_state: query.state,
            expires_at: start.expires_at,
        })
        .await?;
    match start.action {
        SamlLoginAction::Redirect(url) => Ok((
            StatusCode::FOUND,
            [(
                LOCATION,
                HeaderValue::from_str(&url)
                    .map_err(|_| ApiError::internal("SAML redirect URL is not a valid header"))?,
            )],
        )
            .into_response()),
        SamlLoginAction::Post(html) => Ok(Html(html).into_response()),
    }
}

fn saml_form_value(body: &[u8], name: &str) -> Result<String, ApiError> {
    let mut values = url::form_urlencoded::parse(body)
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned());
    let value = values.next().ok_or_else(|| {
        ApiError::bad_request(
            "invalid_saml_response",
            format!("missing {name} form field"),
        )
    })?;
    if values.next().is_some() {
        return Err(ApiError::bad_request(
            "invalid_saml_response",
            format!("duplicate {name} form field"),
        ));
    }
    Ok(value)
}

/// `POST /auth/saml/acs` — Assertion Consumer Service.
pub async fn saml_acs(State(state): State<AppState>, body: Bytes) -> Result<Response, ApiError> {
    if body.len() > 2 * 1024 * 1024 {
        return Err(ApiError::bad_request(
            "saml_response_too_large",
            "SAML response exceeds 2 MiB",
        ));
    }
    let encoded_response = saml_form_value(&body, "SAMLResponse")?;
    let relay_state = saml_form_value(&body, "RelayState")?;
    let runtime = state.auth.saml_runtime()?;
    let pending = state
        .backend
        .consume_saml_auth_request(&relay_state)
        .await?
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_saml_relay_state",
                "SAML RelayState is unknown, expired, or already used",
            )
        })?;
    let assertion = runtime.complete_response(&encoded_response, &pending.request_id)?;
    let redirect_uri = pending.redirect_uri;
    let client_state = pending.client_state;
    let tenant_id = state
        .auth
        .config()
        .saml
        .as_ref()
        .ok_or(AuthError::Misconfigured)?
        .default_tenant_id;
    let code = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let code_hash = hash_share_token(&code);
    let completed = state
        .backend
        .complete_saml_login(SamlLoginCompletion {
            tenant_id,
            issuer: assertion.issuer,
            subject: assertion.subject,
            email: assertion.email,
            display_name: assertion.display_name,
            assertion_id: assertion.assertion_id,
            replay_until: assertion.replay_until,
            code_hash,
            redirect_uri: redirect_uri.clone(),
            client_state: client_state.clone(),
            code_expires_at: Utc::now() + Duration::seconds(60),
        })
        .await?;
    if completed.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "saml_assertion_replayed",
            "SAML assertion has already been used",
        ));
    }
    let mut target = url::Url::parse(&redirect_uri)
        .map_err(|_| ApiError::internal("invalid validated SAML redirect URI"))?;
    target
        .query_pairs_mut()
        .append_pair("saml_code", &code)
        .append_pair("state", &client_state);
    Ok((
        StatusCode::FOUND,
        [(
            LOCATION,
            HeaderValue::from_str(target.as_str())
                .map_err(|_| ApiError::internal("SAML callback URL is not a valid header"))?,
        )],
    )
        .into_response())
}

/// Request body of `POST /auth/saml/exchange`.
#[derive(Debug, Deserialize)]
pub struct SamlExchangeRequest {
    /// One-time code returned to the client callback.
    pub code: String,
}

/// `POST /auth/saml/exchange` — exchanges a one-time code for a session token.
pub async fn saml_exchange(
    State(state): State<AppState>,
    Json(body): Json<SamlExchangeRequest>,
) -> Result<Json<lanting_auth::SamlTokenResponse>, ApiError> {
    if !valid_share_token(&body.code) {
        return Err(ApiError::bad_request(
            "invalid_saml_code",
            "SAML authorization code is invalid",
        ));
    }
    let code_hash = hash_share_token(&body.code);
    let row = state
        .backend
        .consume_saml_auth_code(&code_hash)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "invalid_saml_code",
                "SAML authorization code is invalid, expired, or already used",
            )
        })?;
    let token = state
        .auth
        .saml_runtime()?
        .issue_session_token(&SamlSessionIdentity {
            tenant_id: row.tenant_id,
            user_id: row.user_id,
            issuer: row.issuer,
            subject: row.subject,
            email: row.email,
            display_name: row.display_name,
        })?;
    Ok(Json(token))
}

pub(crate) fn experimental_features_enabled() -> bool {
    parse_feature_flag(
        std::env::var("LANTING_EXPERIMENTAL_FEATURES")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn parse_feature_flag(raw: Option<&str>) -> bool {
    raw.map(|value| {
        !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    })
    .unwrap_or(true)
}

/// `GET /me` — current identity and workspace memberships.
pub async fn me(
    State(state): State<AppState>,
    IdentityAuth(identity): IdentityAuth,
) -> Result<Json<MeView>, ApiError> {
    Ok(Json(state.backend.me(&identity).await?))
}

/// Request body of `PATCH /me`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateMeRequest {
    /// New display name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Complete replacement preference object.
    #[serde(default)]
    pub preferences: Option<serde_json::Value>,
}

fn validate_personalization_preferences(preferences: &serde_json::Value) -> Result<(), ApiError> {
    for (key, max_chars) in [
        ("nickname", 80),
        ("occupation", 120),
        ("about_user", 2000),
        ("custom_instructions", 4000),
    ] {
        match preferences.get(key) {
            None | Some(serde_json::Value::Null) => {}
            Some(serde_json::Value::String(value)) if value.chars().count() <= max_chars => {}
            Some(serde_json::Value::String(_)) => {
                return Err(ApiError::bad_request(
                    "invalid_preferences",
                    format!("preferences.{key} must be at most {max_chars} characters"),
                ));
            }
            Some(_) => {
                return Err(ApiError::bad_request(
                    "invalid_preferences",
                    format!("preferences.{key} must be a string"),
                ));
            }
        }
    }
    match preferences.get("speech_language") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(value))
            if matches!(
                value.as_str(),
                "zh-CN"
                    | "zh-TW"
                    | "en-US"
                    | "ja-JP"
                    | "ko-KR"
                    | "es-ES"
                    | "fr-FR"
                    | "de-DE"
                    | "pt-BR"
                    | "it-IT"
                    | "hi-IN"
                    | "ar-SA"
            ) => {}
        Some(_) => {
            return Err(ApiError::bad_request(
                "invalid_preferences",
                "preferences.speech_language must be a supported BCP 47 language tag",
            ));
        }
    }
    Ok(())
}

/// `PATCH /me` — updates the authenticated user's profile and preferences.
pub async fn update_me(
    State(state): State<AppState>,
    IdentityAuth(identity): IdentityAuth,
    Json(body): Json<UpdateMeRequest>,
) -> Result<Json<MeView>, ApiError> {
    let display_name = body.display_name.map(|value| value.trim().to_owned());
    if let Some(name) = display_name.as_deref()
        && (name.is_empty() || name.chars().count() > 120)
    {
        return Err(ApiError::bad_request(
            "invalid_display_name",
            "display name must be 1..=120 characters",
        ));
    }
    if let Some(preferences) = body.preferences.as_ref()
        && !preferences.is_object()
    {
        return Err(ApiError::bad_request(
            "invalid_preferences",
            "preferences must be a JSON object",
        ));
    }
    if let Some(preferences) = body.preferences.as_ref() {
        validate_personalization_preferences(preferences)?;
    }
    Ok(Json(
        state
            .backend
            .update_me(&identity, display_name.as_deref(), body.preferences)
            .await?,
    ))
}

fn validate_locked_chat_pin(pin: &str) -> Result<(), ApiError> {
    if pin.len() != 4 || !pin.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ApiError::bad_request(
            "invalid_locked_chat_pin_format",
            "locked chat PIN must contain exactly 4 digits",
        ));
    }
    Ok(())
}

/// `GET /me/locked-chat-pin` — whether the caller configured a PIN.
pub async fn get_locked_chat_pin(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<LockedChatPinView>, ApiError> {
    Ok(Json(
        state
            .backend
            .get_locked_chat_pin(principal.tenant_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `PUT /me/locked-chat-pin`.
#[derive(Debug, Deserialize)]
pub struct SetLockedChatPinRequest {
    /// Current PIN when rotating an existing PIN.
    #[serde(default)]
    pub current_pin: Option<String>,
    /// New 4-digit PIN.
    pub pin: String,
}

/// `PUT /me/locked-chat-pin` — configures or rotates the account PIN.
pub async fn set_locked_chat_pin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<SetLockedChatPinRequest>,
) -> Result<Json<LockedChatPinView>, ApiError> {
    validate_locked_chat_pin(&body.pin)?;
    if let Some(current) = body.current_pin.as_deref() {
        validate_locked_chat_pin(current)?;
    }
    let status = state
        .backend
        .set_locked_chat_pin(
            principal.tenant_id,
            principal.user_id,
            body.current_pin.as_deref(),
            &body.pin,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "locked_chat.pin.set",
        )
        .await;
    Ok(Json(status))
}

/// Request body of `DELETE /me/locked-chat-pin`.
#[derive(Debug, Deserialize)]
pub struct LockedChatPinRequest {
    /// Current PIN.
    pub pin: String,
}

/// `DELETE /me/locked-chat-pin` — removes the PIN and unlocks owned chats.
pub async fn remove_locked_chat_pin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<LockedChatPinRequest>,
) -> Result<Json<LockedChatPinView>, ApiError> {
    validate_locked_chat_pin(&body.pin)?;
    let status = state
        .backend
        .remove_locked_chat_pin(principal.tenant_id, principal.user_id, &body.pin)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "locked_chat.pin.remove",
        )
        .await;
    Ok(Json(status))
}

/// Request body of `POST /me/locked-chat/unlock`.
#[derive(Debug, Deserialize)]
pub struct UnlockLockedChatRequest {
    /// Current 4-digit PIN.
    pub pin: String,
}

/// `POST /me/locked-chat/unlock` — issues a short-lived unlock grant.
pub async fn unlock_locked_chat(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<UnlockLockedChatRequest>,
) -> Result<Json<LockedChatUnlockView>, ApiError> {
    validate_locked_chat_pin(&body.pin)?;
    let grant = state
        .backend
        .unlock_locked_chat(principal.tenant_id, principal.user_id, &body.pin)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "locked_chat.unlock",
        )
        .await;
    Ok(Json(grant))
}

/// `GET /me/builder-profile` — the caller's public builder profile.
pub async fn get_builder_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<BuilderProfileView>, ApiError> {
    Ok(Json(
        state
            .backend
            .get_builder_profile(principal.tenant_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `PUT /me/builder-profile`.
#[derive(Debug, Deserialize)]
pub struct UpdateBuilderProfileRequest {
    /// Public builder display name.
    pub display_name: String,
    /// Optional public website URL.
    #[serde(default)]
    pub website_url: Option<String>,
}

/// `PUT /me/builder-profile` — saves the caller's public builder identity.
pub async fn update_builder_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<UpdateBuilderProfileRequest>,
) -> Result<Json<BuilderProfileView>, ApiError> {
    let display_name = body.display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 80 {
        return Err(ApiError::bad_request(
            "invalid_builder_name",
            "builder display name must be 1..=80 characters",
        ));
    }
    let website = body
        .website_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let normalized = website
        .map(normalize_builder_website)
        .transpose()
        .map_err(|message| ApiError::bad_request("invalid_builder_website", message))?;
    Ok(Json(
        state
            .backend
            .update_builder_profile(
                principal.tenant_id,
                principal.user_id,
                display_name,
                normalized.as_ref().map(|value| value.url.as_str()),
                normalized.as_ref().map(|value| value.domain.as_str()),
            )
            .await?,
    ))
}

/// `POST /me/builder-profile/verify` — checks the pending DNS TXT record.
pub async fn verify_builder_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<BuilderProfileView>, ApiError> {
    let profile = state
        .backend
        .get_builder_profile(principal.tenant_id, principal.user_id)
        .await?;
    if profile.domain_verified {
        return Ok(Json(profile));
    }
    let (Some(domain), Some(token)) = (
        profile.domain.as_deref(),
        profile.verification_token.as_deref(),
    ) else {
        return Err(ApiError::bad_request(
            "builder_verification_not_started",
            "save a public website before verifying its domain",
        ));
    };
    let verified = state
        .builder_verifier
        .verify(domain, token)
        .await
        .map_err(|message| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "builder_verification_failed",
                message,
            )
        })?;
    if !verified {
        let record = crate::builder_profile::verification_record(domain);
        let value = crate::builder_profile::verification_value(token);
        return Err(ApiError::bad_request(
            "builder_domain_not_verified",
            format!("add TXT record {record} with value {value} and retry"),
        ));
    }
    Ok(Json(
        state
            .backend
            .mark_builder_domain_verified(principal.tenant_id, principal.user_id, token)
            .await?,
    ))
}

const RESERVED_PUBLIC_PROFILE_SLUGS: &[&str] = &[
    "admin", "api", "auth", "login", "logout", "me", "profiles", "settings", "sites",
];

fn is_valid_public_profile_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (3..=32).contains(&bytes.len())
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && !slug.contains("--")
        && !RESERVED_PUBLIC_PROFILE_SLUGS.contains(&slug)
}

fn normalize_public_profile_slug(raw: &str) -> Result<String, ApiError> {
    let slug = raw.trim().to_ascii_lowercase();
    if !is_valid_public_profile_slug(&slug) {
        return Err(ApiError::bad_request(
            "invalid_public_profile_slug",
            "public profile slug must be 3..=32 lowercase letters, digits or single hyphens",
        ));
    }
    Ok(slug)
}

/// `GET /me/public-profile` — the caller's profile and selectable Sites.
pub async fn get_my_public_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<MyPublicProfileView>, ApiError> {
    Ok(Json(
        state
            .backend
            .get_my_public_profile(principal.tenant_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `PUT /me/public-profile`.
#[derive(Debug, Deserialize)]
pub struct UpdatePublicProfileRequest {
    /// Public profile slug.
    pub slug: String,
    /// Short public biography.
    #[serde(default)]
    pub bio: String,
    /// Whether the profile can be resolved publicly.
    #[serde(default)]
    pub is_public: bool,
}

/// `PUT /me/public-profile` — saves the caller's public profile.
pub async fn update_my_public_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<UpdatePublicProfileRequest>,
) -> Result<Json<MyPublicProfileView>, ApiError> {
    let slug = normalize_public_profile_slug(&body.slug)?;
    let bio = body.bio.trim();
    if bio.chars().count() > 1_000 {
        return Err(ApiError::bad_request(
            "invalid_public_profile_bio",
            "public profile bio must be at most 1000 characters",
        ));
    }
    let profile = state
        .backend
        .update_my_public_profile(
            principal.tenant_id,
            principal.user_id,
            &slug,
            bio,
            body.is_public,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "public_profile.update",
        )
        .await;
    Ok(Json(profile))
}

/// `PUT /me/public-profile/sites/{site_id}` — shows an owned Site on the profile.
pub async fn add_my_public_profile_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(site_id): Path<Uuid>,
) -> Result<Json<MyPublicProfileView>, ApiError> {
    let profile = state
        .backend
        .add_my_public_profile_site(principal.tenant_id, principal.user_id, site_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "public_profile.site.add",
        )
        .await;
    Ok(Json(profile))
}

/// `DELETE /me/public-profile/sites/{site_id}` — removes a Site from the profile.
pub async fn remove_my_public_profile_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(site_id): Path<Uuid>,
) -> Result<Json<MyPublicProfileView>, ApiError> {
    let profile = state
        .backend
        .remove_my_public_profile_site(principal.tenant_id, principal.user_id, site_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "public_profile.site.remove",
        )
        .await;
    Ok(Json(profile))
}

/// `GET /me/export` — exports the caller's personal data without secrets.
pub async fn export_me(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        state
            .backend
            .export_my_data(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// `POST /imports/preview` — validates and previews another agent's setup.
pub async fn preview_workspace_import(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(input): Json<WorkspaceImportInput>,
) -> Result<Json<WorkspaceImportPreview>, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let (input, permission_warnings) = normalize_workspace_import(input, principal.role)?;
    let mut preview = state
        .backend
        .preview_workspace_import(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &input,
        )
        .await?;
    preview.warnings.extend(permission_warnings);
    Ok(Json(preview))
}

/// `POST /imports` — imports supported setup without overwriting existing items.
pub async fn import_workspace(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(input): Json<WorkspaceImportInput>,
) -> Result<(StatusCode, Json<WorkspaceImportResult>), ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let (input, permission_warnings) = normalize_workspace_import(input, principal.role)?;
    let mut result = state
        .backend
        .import_workspace(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            input,
        )
        .await?;
    result.warnings.extend(permission_warnings);
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "workspace.import",
        )
        .await;
    Ok((StatusCode::CREATED, Json(result)))
}

const LOCAL_IMPORT_COMPUTER_ID: &str = "00000000-0000-0000-0000-6c6f63616c63";

/// Request body of `POST /imports/scan`.
#[derive(Debug, Deserialize)]
pub struct ImportScanRequest {
    /// Source agent label.
    pub source: String,
    /// Optional workspace-relative directory; defaults to the source's usual path.
    #[serde(default)]
    pub path: Option<String>,
}

/// Request body of `POST /imports/scan/import`.
#[derive(Debug, Deserialize)]
pub struct ImportScanImportRequest {
    /// Source agent label.
    pub source: String,
    /// Session keys returned by `POST /imports/scan`.
    pub keys: Vec<String>,
}

/// `POST /imports/scan` — discovers local agent sessions for manual selection.
pub async fn scan_workspace_import(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ImportScanRequest>,
) -> Result<Json<Vec<ImportScanSessionView>>, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let source = normalize_import_source(&body.source)?;
    let root = body
        .path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_import_path(&source).to_owned());
    let computer_id = local_import_computer();
    let files = scan_import_files(&state, computer_id, &root).await?;
    let mut sessions = Vec::new();
    for path in files {
        if sessions.len() >= 300 {
            break;
        }
        let content = state
            .computer_ops
            .read(computer_id, &path)
            .await
            .map_err(import_computer_error)?;
        for (index, chat) in parse_import_chats(&source, &path, &content.content)
            .into_iter()
            .enumerate()
        {
            if chat.messages.is_empty() {
                continue;
            }
            let preview = chat
                .messages
                .iter()
                .find(|message| message.role == ImportMessageRole::User)
                .or_else(|| chat.messages.first())
                .map(|message| message.content.chars().take(120).collect::<String>())
                .unwrap_or_default();
            sessions.push(ImportScanSessionView {
                key: format!("{path}#{index}"),
                title: chat.title,
                source: source.clone(),
                path: path.clone(),
                message_count: chat.messages.len(),
                preview,
            });
            if sessions.len() >= 300 {
                break;
            }
        }
    }
    Ok(Json(sessions))
}

/// `POST /imports/scan/import` — imports only the selected scanned sessions.
pub async fn import_scanned_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ImportScanImportRequest>,
) -> Result<(StatusCode, Json<WorkspaceImportResult>), ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let source = normalize_import_source(&body.source)?;
    if body.keys.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_import_selection",
            "select at least one session to import",
        ));
    }
    let computer_id = local_import_computer();
    let mut chats = Vec::new();
    for key in body.keys.iter().take(200) {
        let (path, index) = parse_scan_key(key)?;
        if !is_import_file(&path) {
            return Err(ApiError::bad_request(
                "invalid_import_selection",
                "selected path is not an importable session file",
            ));
        }
        let content = state
            .computer_ops
            .read(computer_id, &path)
            .await
            .map_err(import_computer_error)?;
        let parsed = parse_import_chats(&source, &path, &content.content);
        if let Some(chat) = parsed.get(index) {
            chats.push(chat.clone());
        }
    }
    if chats.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_import_selection",
            "no selected sessions could be parsed",
        ));
    }
    let input = WorkspaceImportInput {
        source,
        payload: WorkspaceImportBundle {
            chats,
            ..WorkspaceImportBundle::default()
        },
    };
    let (input, permission_warnings) = normalize_workspace_import(input, principal.role)?;
    let mut result = state
        .backend
        .import_workspace(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            input,
        )
        .await?;
    result.warnings.extend(permission_warnings);
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "workspace.import.scan",
        )
        .await;
    Ok((StatusCode::CREATED, Json(result)))
}

fn local_import_computer() -> ComputerId {
    ComputerId::new(
        LOCAL_IMPORT_COMPUTER_ID
            .parse()
            .expect("the local import computer id is a valid UUID"),
    )
}

fn import_computer_error(err: crate::computer_ops::ComputerOpsError) -> ApiError {
    if err.status == 404 {
        return ApiError::not_found(err.message);
    }
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "computer_daemon_unavailable",
        format!("could not access local computer: {}", err.message),
    )
}

fn default_import_path(source: &str) -> &'static str {
    match source {
        "claude-code" => ".claude/projects",
        "claude-cowork" => ".claude",
        "cursor" => ".cursor",
        "lanting" => "Downloads",
        _ => ".",
    }
}

async fn scan_import_files(
    state: &AppState,
    computer_id: ComputerId,
    root: &str,
) -> Result<Vec<String>, ApiError> {
    let mut files = Vec::new();
    let mut pending = vec![(root.to_owned(), 0usize)];
    while let Some((path, depth)) = pending.pop() {
        if files.len() >= 300 {
            break;
        }
        let listing = state
            .computer_ops
            .list(computer_id, &path)
            .await
            .map_err(import_computer_error)?;
        for entry in listing.entries {
            if files.len() >= 300 {
                break;
            }
            let child = if path.is_empty() || path == "." {
                entry.name.clone()
            } else {
                format!("{}/{}", path.trim_end_matches('/'), entry.name)
            };
            if entry.kind == "directory" {
                if depth < 4
                    && !matches!(
                        entry.name.as_str(),
                        ".git" | "node_modules" | "target" | "dist" | "build" | "vendor"
                    )
                {
                    pending.push((child, depth + 1));
                }
            } else if entry.kind == "file"
                && entry.size <= 2 * 1024 * 1024
                && is_import_file(&entry.name)
            {
                files.push(child);
            }
        }
    }
    files.sort();
    Ok(files)
}

fn is_import_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".json")
        || lower.ends_with(".jsonl")
        || lower.ends_with(".ndjson")
        || lower.ends_with(".txt")
        || lower.ends_with(".md")
}

fn parse_scan_key(key: &str) -> Result<(String, usize), ApiError> {
    let (path, index) = key.rsplit_once('#').unwrap_or((key, "0"));
    let path = path.trim();
    if path.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_import_selection",
            "session key is empty",
        ));
    }
    let index = index.parse::<usize>().map_err(|_| {
        ApiError::bad_request("invalid_import_selection", "session key index is invalid")
    })?;
    Ok((path.to_owned(), index))
}

fn parse_import_chats(source: &str, path: &str, content: &str) -> Vec<ImportChat> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".ndjson") {
        let mut messages = Vec::new();
        let mut title = None;
        for line in trimmed.lines() {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
                continue;
            };
            if title.is_none() {
                title = value
                    .get("summary")
                    .or_else(|| value.get("title"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
            }
            if let Some(message) = parse_import_message(&value) {
                messages.push(message);
            }
        }
        if messages.is_empty() {
            return Vec::new();
        }
        return vec![ImportChat {
            title: title.unwrap_or_else(|| import_fallback_title(path, &messages)),
            project: None,
            messages,
        }];
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let chats = chats_from_json(source, path, &value);
        if !chats.is_empty() {
            return chats;
        }
    }
    let messages = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| ImportMessage {
            role: ImportMessageRole::User,
            content: line.to_owned(),
        })
        .collect::<Vec<_>>();
    if messages.is_empty() {
        Vec::new()
    } else {
        vec![ImportChat {
            title: import_fallback_title(path, &messages),
            project: None,
            messages,
        }]
    }
}

fn chats_from_json(source: &str, path: &str, value: &serde_json::Value) -> Vec<ImportChat> {
    let _ = source;
    if let Some(items) = value
        .get("chats")
        .or_else(|| value.get("conversations"))
        .or_else(|| value.get("sessions"))
        .and_then(serde_json::Value::as_array)
    {
        let chats = items
            .iter()
            .filter_map(|item| chat_from_json(path, item))
            .collect::<Vec<_>>();
        if !chats.is_empty() {
            return chats;
        }
    }
    if let Some(items) = value.as_array() {
        if items.iter().any(|item| {
            item.get("messages").is_some()
                || item.get("conversation").is_some()
                || item.get("turns").is_some()
        }) {
            let chats = items
                .iter()
                .filter_map(|item| chat_from_json(path, item))
                .collect::<Vec<_>>();
            if !chats.is_empty() {
                return chats;
            }
        }
        let messages = items
            .iter()
            .filter_map(parse_import_message)
            .collect::<Vec<_>>();
        if !messages.is_empty() {
            return vec![ImportChat {
                title: import_fallback_title(path, &messages),
                project: None,
                messages,
            }];
        }
    }
    chat_from_json(path, value).into_iter().collect()
}

fn chat_from_json(path: &str, value: &serde_json::Value) -> Option<ImportChat> {
    let message_values = value
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.get("turns").and_then(serde_json::Value::as_array))
        .or_else(|| {
            value
                .get("conversation")
                .and_then(serde_json::Value::as_array)
        });
    let messages = message_values
        .map(|items| {
            items
                .iter()
                .filter_map(parse_import_message)
                .collect::<Vec<_>>()
        })
        .or_else(|| parse_import_message(value).map(|message| vec![message]))?;
    if messages.is_empty() {
        return None;
    }
    let title = value
        .get("title")
        .or_else(|| value.get("name"))
        .or_else(|| value.get("summary"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| import_fallback_title(path, &messages));
    let project = value
        .get("project")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Some(ImportChat {
        title,
        project,
        messages,
    })
}

fn parse_import_message(value: &serde_json::Value) -> Option<ImportMessage> {
    let object = value.as_object()?;
    let nested = object.get("message").and_then(serde_json::Value::as_object);
    let role_raw = object
        .get("role")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            nested
                .and_then(|message| message.get("role"))
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| object.get("type").and_then(serde_json::Value::as_str))?;
    let role = match role_raw.trim().to_ascii_lowercase().as_str() {
        "user" | "human" => ImportMessageRole::User,
        "assistant" | "ai" | "model" => ImportMessageRole::Assistant,
        _ => return None,
    };
    let content = object
        .get("content")
        .or_else(|| object.get("text"))
        .or_else(|| nested.and_then(|message| message.get("content")))
        .or_else(|| nested.and_then(|message| message.get("text")))
        .and_then(extract_import_text)?;
    let content = content.trim();
    if content.is_empty() {
        return None;
    }
    Some(ImportMessage {
        role,
        content: content.to_owned(),
    })
}

fn extract_import_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item {
                    serde_json::Value::String(text) => parts.push(text.clone()),
                    serde_json::Value::Object(object) => {
                        if let Some(text) = object
                            .get("text")
                            .or_else(|| object.get("content"))
                            .and_then(serde_json::Value::as_str)
                        {
                            parts.push(text.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        serde_json::Value::Object(object) => object
            .get("text")
            .or_else(|| object.get("content"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        _ => None,
    }
}

fn import_fallback_title(path: &str, messages: &[ImportMessage]) -> String {
    if let Some(message) = messages
        .iter()
        .find(|message| message.role == ImportMessageRole::User)
        .or_else(|| messages.first())
    {
        let text = message.content.trim();
        let title: String = text.chars().take(60).collect();
        if !title.is_empty() {
            return title;
        }
    }
    path.rsplit('/')
        .next()
        .unwrap_or("Imported chat")
        .trim_end_matches(".jsonl")
        .trim_end_matches(".json")
        .trim_end_matches(".ndjson")
        .trim_end_matches(".txt")
        .trim_end_matches(".md")
        .to_owned()
}

fn normalize_import_source(raw: &str) -> Result<String, ApiError> {
    let source = raw.trim().to_ascii_lowercase();
    if !matches!(
        source.as_str(),
        "claude-code" | "claude-cowork" | "cursor" | "lanting" | "generic"
    ) {
        return Err(ApiError::bad_request(
            "invalid_import_source",
            "source must be claude-code, claude-cowork, cursor, lanting or generic",
        ));
    }
    Ok(source)
}

fn normalize_workspace_import(
    mut input: WorkspaceImportInput,
    role: Role,
) -> Result<(WorkspaceImportInput, Vec<String>), ApiError> {
    input.source = normalize_import_source(&input.source)?;
    let mut warnings = Vec::new();
    if !lanting_authz::can(role, Action::WriteTooling) {
        if !input.payload.skills.is_empty() {
            warnings.push("skills require an owner or admin and were skipped".to_owned());
        }
        if !input.payload.mcp_servers.is_empty() {
            warnings.push("MCP servers require an owner or admin and were skipped".to_owned());
        }
        if !input.payload.hooks.is_empty() {
            warnings.push("hooks require an owner or admin and were skipped".to_owned());
        }
        input.payload.skills.clear();
        input.payload.mcp_servers.clear();
        input.payload.hooks.clear();
    }
    if !lanting_authz::can(role, Action::WriteAgent) {
        if !input.payload.agents.is_empty() {
            warnings.push("agents require member access or higher and were skipped".to_owned());
        }
        input.payload.agents.clear();
    }
    let bundle = &mut input.payload;
    if bundle.custom_instructions.trim().chars().count() > 4_000 {
        return Err(ApiError::bad_request(
            "invalid_import_instructions",
            "imported custom instructions must be at most 4000 characters",
        ));
    }
    if bundle.projects.len() > 100
        || bundle.chats.len() > 50
        || bundle.memories.len() > 200
        || bundle.prompts.len() > 200
        || bundle.skills.len() > 100
        || bundle.mcp_servers.len() > 100
        || bundle.hooks.len() > 100
        || bundle.agents.len() > 100
        || bundle
            .chats
            .iter()
            .map(|chat| chat.messages.len())
            .sum::<usize>()
            > 5_000
    {
        return Err(ApiError::bad_request(
            "import_too_large",
            "import exceeds the supported item limits",
        ));
    }
    for project in &mut bundle.projects {
        project.name = project.name.trim().to_owned();
        project.instructions = project.instructions.trim().to_owned();
        if project.name.is_empty()
            || project.name.chars().count() > 120
            || project.instructions.chars().count() > 50_000
            || project
                .default_model
                .as_deref()
                .is_some_and(|model| model.trim().chars().count() > 120)
        {
            return Err(ApiError::bad_request(
                "invalid_import_project",
                "imported project fields are invalid or too long",
            ));
        }
        project.default_model = project
            .default_model
            .take()
            .map(|model| model.trim().to_owned())
            .filter(|model| !model.is_empty());
    }
    for chat in &mut bundle.chats {
        chat.title = chat.title.trim().to_owned();
        chat.project = chat
            .project
            .take()
            .map(|project| project.trim().to_owned())
            .filter(|project| !project.is_empty());
        if chat.title.is_empty() || chat.title.chars().count() > 200 || chat.messages.len() > 500 {
            return Err(ApiError::bad_request(
                "invalid_import_chat",
                "imported chats must have a title and at most 500 messages",
            ));
        }
        for message in &mut chat.messages {
            message.content = message.content.trim().to_owned();
            if message.content.is_empty() || message.content.chars().count() > 100_000 {
                return Err(ApiError::bad_request(
                    "invalid_import_message",
                    "imported messages must be between 1 and 100000 characters",
                ));
            }
        }
    }
    for memory in &mut bundle.memories {
        memory.content = memory.content.trim().to_owned();
        if memory.content.is_empty() || memory.content.chars().count() > 10_000 {
            return Err(ApiError::bad_request(
                "invalid_import_memory",
                "imported memories must be between 1 and 10000 characters",
            ));
        }
    }
    for prompt in &mut bundle.prompts {
        prompt.title = prompt.title.trim().to_owned();
        prompt.body = prompt.body.trim().to_owned();
        validate_prompt_fields(Some(&prompt.title), Some(&prompt.body))?;
    }
    for skill in &mut bundle.skills {
        skill.name = skill.name.trim().to_owned();
        skill.description = skill.description.trim().to_owned();
        skill.version = skill.version.trim().to_owned();
        skill.body = skill.body.trim().to_owned();
        if skill.name.is_empty()
            || skill.name.chars().count() > MAX_SKILL_NAME_CHARS
            || skill.description.chars().count() > MAX_SKILL_DESCRIPTION_CHARS
            || skill.version.chars().count() > MAX_SKILL_VERSION_CHARS
            || skill.body.is_empty()
            || skill.body.chars().count() > MAX_SKILL_BODY_CHARS
        {
            return Err(ApiError::bad_request(
                "invalid_import_skill",
                "imported skill fields are invalid or too long",
            ));
        }
    }
    for server in &mut bundle.mcp_servers {
        server.name = server.name.trim().to_owned();
        server.transport = server.transport.trim().to_ascii_lowercase();
        server.approval_policy = server.approval_policy.trim().to_ascii_lowercase();
        server.endpoint = server
            .endpoint
            .take()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        server.command = server
            .command
            .take()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if server.name.is_empty() || server.name.chars().count() > 120 {
            return Err(ApiError::bad_request(
                "invalid_import_mcp_server",
                "imported MCP server name must be between 1 and 120 characters",
            ));
        }
        match server.transport.as_str() {
            "http" => {
                let endpoint = server.endpoint.as_deref().ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_import_mcp_server",
                        "HTTP MCP import requires an endpoint",
                    )
                })?;
                validate_http_endpoint(endpoint)?;
                if server.command.is_some() {
                    return Err(ApiError::bad_request(
                        "invalid_import_mcp_server",
                        "HTTP MCP import must not set command",
                    ));
                }
            }
            "stdio" => {
                if server.endpoint.is_some() || server.command.is_none() {
                    return Err(ApiError::bad_request(
                        "invalid_import_mcp_server",
                        "stdio MCP import requires command and must not set endpoint",
                    ));
                }
            }
            _ => {
                return Err(ApiError::bad_request(
                    "invalid_import_mcp_server",
                    "imported MCP transport must be http or stdio",
                ));
            }
        }
        validate_approval_policy(&server.approval_policy)?;
        server.allowed_tools = normalize_names(server.allowed_tools.clone());
        if server.allowed_tools.len() > 100
            || server.args.len() > 100
            || server.args.iter().any(|arg| arg.chars().count() > 500)
        {
            return Err(ApiError::bad_request(
                "invalid_import_mcp_server",
                "imported MCP server has too many or oversized arguments/tools",
            ));
        }
    }
    for hook in &mut bundle.hooks {
        let handler_type = if hook.handler_type.trim().is_empty() {
            if hook.server_name.is_some() && hook.tool_name.is_some() {
                "mcp_tool".to_owned()
            } else {
                "command".to_owned()
            }
        } else {
            hook.handler_type.trim().to_ascii_lowercase()
        };
        let validated = validate_agent_hook(AgentHookRequest {
            name: hook.name.clone(),
            event: hook.event.clone(),
            matcher: hook.matcher.clone(),
            handler_type,
            server_name: hook.server_name.clone(),
            tool_name: hook.tool_name.clone(),
            command: hook.command.clone(),
            input_template: hook.input_template.clone(),
            timeout_secs: hook.timeout_secs,
            enabled: hook.enabled,
        })?;
        hook.name = validated.name;
        hook.event = validated.event;
        hook.matcher = validated.matcher;
        hook.handler_type = validated.handler_type;
        hook.server_name = validated.server_name;
        hook.tool_name = validated.tool_name;
        hook.command = validated.command;
        hook.input_template = validated.input_template;
        hook.timeout_secs = validated.timeout_secs;
        hook.enabled = validated.enabled;
    }
    for agent in &mut bundle.agents {
        agent.name = agent.name.trim().to_owned();
        agent.description = normalize_agent_description(agent.description.clone())?;
        agent.system_prompt = agent.system_prompt.trim().to_owned();
        agent.model = agent.model.trim().to_owned();
        agent.conversation_starters =
            normalize_agent_starters(agent.conversation_starters.clone())?;
        if agent.name.is_empty()
            || agent.name.chars().count() > 120
            || agent.model.is_empty()
            || agent.model.chars().count() > 120
            || agent.system_prompt.chars().count() > 100_000
            || agent.tools.len() > 100
            || agent.skills.len() > 100
        {
            return Err(ApiError::bad_request(
                "invalid_import_agent",
                "imported agent fields are invalid or too long",
            ));
        }
    }
    Ok((input, warnings))
}

/// `DELETE /me` — deletes the caller's account unless they are the last owner.
pub async fn delete_me(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<StatusCode, ApiError> {
    state
        .backend
        .delete_my_account(principal.tenant_id, principal.user_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /spaces`.
#[derive(Debug, Deserialize)]
pub struct CreateSpaceRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub parent_space_id: Option<lanting_types::SpaceId>,
    #[serde(default)]
    pub inherit_from_parent: Option<bool>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    #[serde(default)]
    pub workspace_instructions: Option<String>,
}

/// Request body of `PATCH /spaces/{id}`.
#[derive(Debug, Deserialize)]
pub struct UpdateSpaceRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub parent_space_id: Option<Option<lanting_types::SpaceId>>,
    #[serde(default)]
    pub inherit_from_parent: Option<bool>,
    #[serde(default, deserialize_with = "double_option")]
    pub default_model: Option<Option<String>>,
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    #[serde(default)]
    pub workspace_instructions: Option<String>,
}

fn validate_space_models(
    default_model: Option<&str>,
    allowed_models: Option<&[String]>,
) -> Result<(Option<String>, Option<Vec<String>>), ApiError> {
    let find = |raw: &str| {
        let raw = raw.trim();
        lanting_provider::parse_model_reference(raw).map(|_| raw.to_owned())
    };
    let default_model = match default_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => Some(find(raw).ok_or_else(|| {
            ApiError::bad_request("unknown_model", format!("unknown model {raw}"))
        })?),
        None => None,
    };
    let allowed_models = match allowed_models {
        Some(models) => {
            let mut normalized = Vec::new();
            for raw in models {
                let raw = raw.trim();
                if raw.is_empty() {
                    continue;
                }
                let model = find(raw).ok_or_else(|| {
                    ApiError::bad_request("unknown_model", format!("unknown model {raw}"))
                })?;
                if !normalized.contains(&model) {
                    normalized.push(model);
                }
            }
            Some(normalized)
        }
        None => None,
    };
    Ok((default_model, allowed_models))
}

fn validate_workspace_instructions(raw: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.chars().count() > 8000 || trimmed.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_workspace_instructions",
            "workspace_instructions must be at most 8000 characters and contain no NUL",
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

/// `GET /spaces` — spaces available to the caller.
pub async fn list_spaces(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<MembershipView>>, ApiError> {
    authorize(&state, principal, Action::ReadWorkspace)?;
    Ok(Json(
        state
            .backend
            .list_spaces(principal.tenant_id, principal.user_id)
            .await?,
    ))
}

/// `POST /spaces` — creates a space owned by the caller.
pub async fn create_space(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateSpaceRequest>,
) -> Result<(StatusCode, Json<MembershipView>), ApiError> {
    authorize(&state, principal, Action::WriteWorkspace)?;
    if let Some(store) = state.store.as_ref()
        && !store
            .is_platform_admin(principal.user_id)
            .await
            .map_err(ApiError::from)?
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "platform_admin_required",
            "only a platform administrator may create a space",
        ));
    }
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_space",
            "space name is empty",
        ));
    }
    let description = body.description.unwrap_or_default().trim().to_owned();
    if description.chars().count() > 2000 {
        return Err(ApiError::bad_request(
            "invalid_space_description",
            "space description must be at most 2000 characters",
        ));
    }
    let (default_model, allowed_models) = validate_space_models(
        body.default_model.as_deref(),
        body.allowed_models.as_deref(),
    )?;
    let workspace_instructions =
        validate_workspace_instructions(body.workspace_instructions.as_deref())?;
    let membership = state
        .backend
        .create_space(
            principal.tenant_id,
            principal.user_id,
            crate::state::CreateSpaceInput {
                name: name.to_owned(),
                description,
                parent_space_id: body.parent_space_id,
                inherit_from_parent: body.inherit_from_parent.unwrap_or(true),
                default_model,
                allowed_models,
                workspace_instructions,
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            membership.space_id,
            principal.user_id,
            "space.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(membership)))
}

/// `PATCH /spaces/{id}` — renames the active space.
pub async fn update_space(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(space_id): Path<lanting_types::SpaceId>,
    Json(body): Json<UpdateSpaceRequest>,
) -> Result<Json<SpaceView>, ApiError> {
    authorize(&state, principal, Action::WriteWorkspace)?;
    if principal.space_id != space_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "space_mismatch",
            "select the target space before updating it",
        ));
    }
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_space",
            "space name is empty",
        ));
    }
    let description = body.description.map(|value| value.trim().to_owned());
    if description
        .as_ref()
        .is_some_and(|value| value.chars().count() > 2000)
    {
        return Err(ApiError::bad_request(
            "invalid_space_description",
            "space description must be at most 2000 characters",
        ));
    }
    let default_model = match body.default_model {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Some(None)
            } else {
                let (validated, _) = validate_space_models(Some(trimmed), None)?;
                Some(Some(validated.expect("validated model must be present")))
            }
        }
    };
    let (_, allowed_models) = validate_space_models(None, body.allowed_models.as_deref())?;
    let workspace_instructions =
        validate_workspace_instructions(body.workspace_instructions.as_deref())?;
    let view = state
        .backend
        .update_space(
            principal.tenant_id,
            space_id,
            crate::state::UpdateSpaceInput {
                name: name.to_owned(),
                description,
                parent_space_id: body.parent_space_id,
                inherit_from_parent: body.inherit_from_parent,
                default_model,
                allowed_models,
                workspace_instructions,
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            space_id,
            principal.user_id,
            "space.update",
        )
        .await;
    Ok(Json(view))
}

/// `DELETE /spaces/{id}` — deletes the active space.
pub async fn delete_space(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(space_id): Path<lanting_types::SpaceId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteWorkspace)?;
    if principal.space_id != space_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "space_mismatch",
            "select the target space before deleting it",
        ));
    }
    state
        .backend
        .delete_space(principal.tenant_id, space_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /workspace/config` — effective team configuration for the active space.
pub async fn get_team_config(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<TeamConfigView>, ApiError> {
    authorize(&state, principal, Action::ReadWorkspace)?;
    let models = available_model_views(&state, principal, false, true).await?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "config_unavailable",
            "team configuration storage is unavailable",
        )
    })?;
    let mut tx = store.begin_tenant(principal.tenant_id).await?;
    let effective = space_config::effective_config(&mut tx, principal.space_id).await?;
    let mut mcp_servers = Vec::with_capacity(effective.mcp_servers.len());
    for row in effective.mcp_servers {
        let accounts = integrations::list_mcp_user_oauth_accounts_for_server(
            &mut tx,
            row.id,
            principal.user_id,
        )
        .await?;
        mcp_servers.push(mcp_server_view(row, &accounts));
    }
    let skills = effective.skills.into_iter().map(skill_view).collect();
    let plugins = effective
        .plugins
        .into_iter()
        .map(workspace_plugin_view)
        .collect();
    let ancestors = effective
        .ancestors
        .iter()
        .cloned()
        .map(space_view)
        .collect();
    let space = space_view(effective.space);
    let view = TeamConfigView {
        parent_space_id: space.parent_space_id,
        inherit_from_parent: space.inherit_from_parent,
        space,
        ancestors,
        default_model: effective.settings.default_model,
        allowed_models: effective.settings.allowed_models,
        workspace_instructions: effective.settings.workspace_instructions,
        models,
        mcp_servers,
        skills,
        plugins,
    };
    tx.commit().await?;
    Ok(Json(view))
}

/// Request body of `POST /plugins`.
#[derive(Debug, Deserialize)]
pub struct WorkspacePluginRequest {
    pub plugin_id: String,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub manifest_url: Option<String>,
    #[serde(default)]
    pub manifest: Option<serde_json::Value>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

fn validate_plugin_text(value: &str, field: &str, max: usize) -> Result<String, ApiError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max || trimmed.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_plugin",
            format!("{field} must be 1..={max} characters and contain no NUL"),
        ));
    }
    Ok(trimmed.to_owned())
}

fn validate_plugin_manifest(value: &serde_json::Value) -> Result<(), ApiError> {
    if !value.is_object() {
        return Err(ApiError::bad_request(
            "invalid_plugin_manifest",
            "plugin manifest must be a JSON object",
        ));
    }
    let encoded = serde_json::to_vec(value).map_err(|_| {
        ApiError::bad_request(
            "invalid_plugin_manifest",
            "plugin manifest is not valid JSON",
        )
    })?;
    if encoded.len() > 65_536 {
        return Err(ApiError::bad_request(
            "invalid_plugin_manifest",
            "plugin manifest must be at most 64 KB",
        ));
    }
    Ok(())
}

/// `GET /plugins` — plugin descriptors owned by the active space.
pub async fn list_plugins(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<WorkspacePluginView>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "config_unavailable",
            "plugin storage is unavailable",
        )
    })?;
    let mut tx = store.begin_tenant(principal.tenant_id).await?;
    let rows = workspace_plugins::list(&mut tx, principal.space_id).await?;
    tx.commit().await?;
    Ok(Json(rows.into_iter().map(workspace_plugin_view).collect()))
}

/// `POST /plugins` — registers a server-delivered plugin descriptor.
pub async fn create_plugin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<WorkspacePluginRequest>,
) -> Result<(StatusCode, Json<WorkspacePluginView>), ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "config_unavailable",
            "plugin storage is unavailable",
        )
    })?;
    let plugin_id = validate_plugin_text(&body.plugin_id, "plugin_id", 160)?;
    let name = validate_plugin_text(&body.name, "name", 160)?;
    let version = body.version.unwrap_or_default();
    let description = body.description.unwrap_or_default();
    let manifest = body.manifest.unwrap_or_else(|| serde_json::json!({}));
    validate_plugin_manifest(&manifest)?;
    let mut tx = store.begin_tenant(principal.tenant_id).await?;
    let row = workspace_plugins::create(
        &mut tx,
        principal.space_id,
        workspace_plugins::NewWorkspacePlugin {
            plugin_id: &plugin_id,
            name: &name,
            version: &version,
            description: &description,
            manifest_url: body.manifest_url.as_deref(),
            manifest: &manifest,
            enabled: body.enabled.unwrap_or(true),
        },
    )
    .await?;
    tx.commit().await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "plugin.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(workspace_plugin_view(row))))
}

/// Request body of `PATCH /plugins/{id}`.
#[derive(Debug, Deserialize)]
pub struct WorkspacePluginPatchRequest {
    #[serde(default)]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub manifest_url: Option<Option<String>>,
    #[serde(default)]
    pub manifest: Option<serde_json::Value>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `PATCH /plugins/{id}` — updates one plugin descriptor.
pub async fn update_plugin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<WorkspacePluginPatchRequest>,
) -> Result<Json<WorkspacePluginView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "config_unavailable",
            "plugin storage is unavailable",
        )
    })?;
    let mut tx = store.begin_tenant(principal.tenant_id).await?;
    let manifest_url = body.manifest_url.map(|value| {
        value
            .map(|raw| raw.trim().to_owned())
            .filter(|raw| !raw.is_empty())
    });
    if let Some(manifest) = body.manifest.as_ref() {
        validate_plugin_manifest(manifest)?;
    }
    let row = workspace_plugins::update(
        &mut tx,
        principal.space_id,
        id,
        workspace_plugins::WorkspacePluginPatch {
            plugin_id: body.plugin_id.as_deref(),
            name: body.name.as_deref(),
            version: body.version.as_deref(),
            description: body.description.as_deref(),
            manifest_url: manifest_url.as_ref().map(|value| value.as_deref()),
            manifest: body.manifest.as_ref(),
            enabled: body.enabled,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(workspace_plugin_view(row)))
}

/// `DELETE /plugins/{id}` — removes one plugin descriptor.
pub async fn delete_plugin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "config_unavailable",
            "plugin storage is unavailable",
        )
    })?;
    let mut tx = store.begin_tenant(principal.tenant_id).await?;
    workspace_plugins::delete(&mut tx, principal.space_id, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /members` — members of the active space.
pub async fn list_members(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<MemberView>>, ApiError> {
    authorize(&state, principal, Action::ReadMember)?;
    Ok(Json(
        state
            .backend
            .list_members(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `PATCH /members/{user_id}`.
#[derive(Debug, Deserialize)]
pub struct UpdateMemberRequest {
    pub role: Role,
}

/// Request body of `POST /members` for adding an existing account.
#[derive(Debug, Deserialize)]
pub struct AddMemberRequest {
    pub user_id: lanting_types::UserId,
    pub role: Role,
}

/// `POST /members` — immediately adds an existing user to the active space.
pub async fn add_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<AddMemberRequest>,
) -> Result<(StatusCode, Json<MemberView>), ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    if body.role == Role::Owner {
        return Err(ApiError::bad_request(
            "invalid_space_role",
            "space roles are admin, member and viewer",
        ));
    }
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    let mut tx = store
        .begin_tenant(principal.tenant_id)
        .await
        .map_err(ApiError::from)?;
    memberships::upsert(&mut tx, principal.space_id, body.user_id, body.role)
        .await
        .map_err(ApiError::from)?;
    tx.commit().await.map_err(ApiError::from)?;
    let view = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?
        .into_iter()
        .find(|member| member.user_id == body.user_id)
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "member.add",
        )
        .await;
    Ok((StatusCode::CREATED, Json(view)))
}

/// `PATCH /members/{user_id}` — changes a member role.
pub async fn update_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(user_id): Path<lanting_types::UserId>,
    Json(body): Json<UpdateMemberRequest>,
) -> Result<Json<MemberView>, ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    let members = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?;
    let target = members
        .iter()
        .find(|member| member.user_id == user_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    if principal.role != Role::Owner && (target.role == Role::Owner || body.role == Role::Owner) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "owner_required",
            "only an owner may grant or change an owner role",
        ));
    }
    if body.role == Role::Owner {
        return Err(ApiError::bad_request(
            "invalid_space_role",
            "space roles are admin, member and viewer",
        ));
    }
    if matches!(target.role, Role::Admin | Role::Owner)
        && body.role != Role::Admin
        && members
            .iter()
            .filter(|member| matches!(member.role, Role::Admin | Role::Owner))
            .count()
            <= 1
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "last_space_admin",
            "the last space administrator cannot be demoted",
        ));
    }
    let view = state
        .backend
        .update_member_role(principal.tenant_id, principal.space_id, user_id, body.role)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "member.update_role",
        )
        .await;
    Ok(Json(view))
}

/// `DELETE /members/{user_id}` — removes a member from the active space.
pub async fn delete_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(user_id): Path<lanting_types::UserId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    let members = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?;
    let target = members
        .iter()
        .find(|member| member.user_id == user_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    if principal.role != Role::Owner && target.role == Role::Owner {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "owner_required",
            "only an owner may remove another owner",
        ));
    }
    if matches!(target.role, Role::Admin | Role::Owner)
        && members
            .iter()
            .filter(|member| matches!(member.role, Role::Admin | Role::Owner))
            .count()
            <= 1
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "last_space_admin",
            "the last space administrator cannot be removed",
        ));
    }
    state
        .backend
        .remove_member(principal.tenant_id, principal.space_id, user_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "member.remove",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /invitations`.
#[derive(Debug, Deserialize)]
pub struct CreateInvitationRequest {
    pub email: String,
    pub role: Role,
}

/// `GET /invitations` — invitations of the active space.
pub async fn list_invitations(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<InvitationView>>, ApiError> {
    authorize(&state, principal, Action::InviteMember)?;
    Ok(Json(
        state
            .backend
            .list_invitations(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// `POST /invitations` — creates a one-time invitation token.
pub async fn create_invitation(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateInvitationRequest>,
) -> Result<(StatusCode, Json<CreatedInvitationView>), ApiError> {
    authorize(&state, principal, Action::InviteMember)?;
    let email = body.email.trim().to_ascii_lowercase();
    if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(ApiError::bad_request(
            "invalid_invitation",
            "a valid email address is required",
        ));
    }
    if principal.role != Role::Owner && body.role == Role::Owner {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "owner_required",
            "only an owner may invite another owner",
        ));
    }
    let created = state
        .backend
        .create_invitation(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &email,
            body.role,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "invitation.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `DELETE /invitations/{id}` — revokes an invitation.
pub async fn revoke_invitation(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(invitation_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::InviteMember)?;
    state
        .backend
        .revoke_invitation(principal.tenant_id, principal.space_id, invitation_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /invitations/{token}/accept` — redeems an invitation for the
/// authenticated OIDC identity.
pub async fn accept_invitation(
    State(state): State<AppState>,
    IdentityAuth(identity): IdentityAuth,
    Path(token): Path<String>,
) -> Result<Json<MeView>, ApiError> {
    Ok(Json(
        state.backend.accept_invitation(&identity, &token).await?,
    ))
}

/// Query parameters of `GET /audit-events`.
#[derive(Debug, Default, Deserialize)]
pub struct AuditQuery {
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /audit-events` — newest audit events of the active space.
pub async fn list_audit_events(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Vec<AuditEventView>>, ApiError> {
    authorize(&state, principal, Action::ReadAudit)?;
    Ok(Json(
        state
            .backend
            .list_audit_events(
                principal.tenant_id,
                principal.space_id,
                query.limit.unwrap_or(100),
            )
            .await?,
    ))
}

/// Query parameters of `GET /audit-events/export`.
#[derive(Debug, Default, Deserialize)]
pub struct AuditExportQuery {
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /audit-events/export` — exports filtered audit events as JSON or CSV.
pub async fn export_audit_events(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<AuditExportQuery>,
) -> Result<Response, ApiError> {
    authorize(&state, principal, Action::ReadAudit)?;
    let format = query
        .format
        .as_deref()
        .unwrap_or("json")
        .trim()
        .to_ascii_lowercase();
    let from = query
        .from
        .as_deref()
        .map(|raw| parse_timestamp("from", raw))
        .transpose()?;
    let to = query
        .to
        .as_deref()
        .map(|raw| parse_timestamp("to", raw))
        .transpose()?;
    if from.is_some() && to.is_some() && from >= to {
        return Err(ApiError::bad_request(
            "invalid_range",
            "`from` must be before `to`",
        ));
    }
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let events = state
        .backend
        .list_audit_events_filtered(
            principal.tenant_id,
            principal.space_id,
            from,
            to,
            action,
            query.limit.unwrap_or(1000),
        )
        .await?;
    let (content_type, extension, body) = match format.as_str() {
        "json" => (
            "application/json; charset=utf-8",
            "json",
            serde_json::to_string_pretty(&events)
                .map_err(|error| ApiError::internal(error.to_string()))?,
        ),
        "csv" => ("text/csv; charset=utf-8", "csv", render_audit_csv(&events)),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_export_format",
                "format must be json or csv",
            ));
        }
    };
    let disposition = format!("attachment; filename=\"audit-events.{extension}\"");
    Ok((
        [
            (CONTENT_TYPE, content_type),
            (CONTENT_DISPOSITION, disposition.as_str()),
        ],
        body,
    )
        .into_response())
}

fn render_audit_csv(events: &[AuditEventView]) -> String {
    let mut out = String::from("id,created_at,user_id,action,resource,metadata\n");
    for event in events {
        let row = [
            event.id.to_string(),
            event.created_at.to_rfc3339(),
            event.user_id.map(|id| id.to_string()).unwrap_or_default(),
            event.action.clone(),
            event.resource.clone(),
            event.metadata.to_string(),
        ];
        out.push_str(
            &row.iter()
                .map(|value| csv_escape(value))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// Query parameters of the workspace compliance search and export.
#[derive(Debug, Default, Deserialize)]
pub struct ComplianceQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub user_id: Option<lanting_types::UserId>,
    #[serde(default)]
    pub session_id: Option<SessionId>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub format: Option<String>,
}

fn compliance_filter(query: &ComplianceQuery) -> Result<ComplianceSearchFilter, ApiError> {
    let keyword = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if keyword
        .as_ref()
        .is_some_and(|value| value.chars().count() > MAX_QUERY_CHARS)
    {
        return Err(ApiError::bad_request(
            "query_too_long",
            format!("compliance query must be at most {MAX_QUERY_CHARS} characters"),
        ));
    }
    let from = query
        .from
        .as_deref()
        .map(|raw| parse_timestamp("from", raw))
        .transpose()?;
    let to = query
        .to
        .as_deref()
        .map(|raw| parse_timestamp("to", raw))
        .transpose()?;
    if from.is_some() && to.is_some() && from >= to {
        return Err(ApiError::bad_request(
            "invalid_range",
            "`from` must be before `to`",
        ));
    }
    Ok(ComplianceSearchFilter {
        query: keyword,
        from,
        to,
        user_id: query.user_id,
        session_id: query.session_id,
        limit: query.limit.unwrap_or(100).clamp(1, 200),
    })
}

/// `GET /compliance/conversations` — search workspace conversations for
/// compliance and eDiscovery.
pub async fn search_compliance_conversations(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ComplianceQuery>,
) -> Result<Json<ComplianceExportView>, ApiError> {
    authorize(&state, principal, Action::ReadAudit)?;
    let filter = compliance_filter(&query)?;
    Ok(Json(
        state
            .backend
            .search_compliance(principal.tenant_id, principal.space_id, filter)
            .await?,
    ))
}

/// `GET /compliance/export` — exports matching conversations as JSON, JSONL
/// or a normalized message CSV.
pub async fn export_compliance(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ComplianceQuery>,
) -> Result<Response, ApiError> {
    authorize(&state, principal, Action::ReadAudit)?;
    let filter = compliance_filter(&query)?;
    let format = query
        .format
        .as_deref()
        .unwrap_or("jsonl")
        .trim()
        .to_ascii_lowercase();
    let result = state
        .backend
        .search_compliance(principal.tenant_id, principal.space_id, filter)
        .await?;
    let (content_type, extension, body) = match format.as_str() {
        "json" => (
            "application/json; charset=utf-8",
            "json",
            serde_json::to_string_pretty(&result)
                .map_err(|error| ApiError::internal(error.to_string()))?,
        ),
        "jsonl" => (
            "application/x-ndjson; charset=utf-8",
            "jsonl",
            render_compliance_jsonl(&result)?,
        ),
        "csv" => (
            "text/csv; charset=utf-8",
            "csv",
            render_compliance_csv(&result)?,
        ),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_export_format",
                "format must be json, jsonl or csv",
            ));
        }
    };
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "compliance.export",
        )
        .await;
    let disposition = format!("attachment; filename=\"compliance-export.{extension}\"");
    Ok((
        [
            (CONTENT_TYPE, content_type),
            (CONTENT_DISPOSITION, disposition.as_str()),
        ],
        body,
    )
        .into_response())
}

fn render_compliance_jsonl(result: &ComplianceExportView) -> Result<String, ApiError> {
    let mut out = String::new();
    for conversation in &result.conversations {
        out.push_str(
            &serde_json::to_string(conversation)
                .map_err(|error| ApiError::internal(error.to_string()))?,
        );
        out.push('\n');
    }
    Ok(out)
}

fn render_compliance_csv(result: &ComplianceExportView) -> Result<String, ApiError> {
    let mut out = String::from(
        "conversation_id,conversation_title,temporary,group_chat,branched,\
         conversation_created_by_user_id,conversation_created_by_email,\
         conversation_created_at,conversation_updated_at,message_id,\
         message_created_at,role,author_user_id,author_email,text,parts_json\n",
    );
    for conversation in &result.conversations {
        if conversation.messages.is_empty() {
            let row = [
                conversation.id.to_string(),
                conversation.title.clone(),
                conversation.temporary.to_string(),
                conversation.group_chat.to_string(),
                conversation.branched.to_string(),
                conversation
                    .created_by_user_id
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                conversation.created_by_email.clone().unwrap_or_default(),
                conversation.created_at.to_rfc3339(),
                conversation.updated_at.to_rfc3339(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                "[]".to_owned(),
            ];
            out.push_str(
                &row.iter()
                    .map(|value| compliance_csv_cell(value))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
            continue;
        }
        for message in &conversation.messages {
            let parts_json = serde_json::to_string(&message.parts)
                .map_err(|error| ApiError::internal(error.to_string()))?;
            let row = [
                conversation.id.to_string(),
                conversation.title.clone(),
                conversation.temporary.to_string(),
                conversation.group_chat.to_string(),
                conversation.branched.to_string(),
                conversation
                    .created_by_user_id
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                conversation.created_by_email.clone().unwrap_or_default(),
                conversation.created_at.to_rfc3339(),
                conversation.updated_at.to_rfc3339(),
                message.id.to_string(),
                message.created_at.to_rfc3339(),
                serde_json::to_value(message.role)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                message
                    .created_by_user_id
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                message.created_by_email.clone().unwrap_or_default(),
                compliance_parts_text(&message.parts),
                parts_json,
            ];
            out.push_str(
                &row.iter()
                    .map(|value| compliance_csv_cell(value))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        }
    }
    Ok(out)
}

fn compliance_csv_cell(value: &str) -> String {
    let protected = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    csv_escape(&protected)
}

fn compliance_parts_text(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|part| match part {
            Part::Text { text } | Part::Reasoning { text } => text.clone(),
            Part::ToolCall { name, args, .. } => format!("{name} {args}"),
            Part::ToolResult { content, .. } => content.clone(),
            Part::Attachment { text, name, .. } => format!("{name}\n{text}"),
            Part::Image { url } | Part::Video { url } => url.clone(),
            Part::File { name, url, .. } => format!("{name} {url}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `POST /mcp` — minimal streamable-HTTP JSON-RPC endpoint exposing platform
/// session and knowledge tools to external agents.
pub async fn mcp_rpc(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let principal = mcp_principal(&state, &headers).await?;
    crate::state::scope_actor(principal, mcp_rpc_for_principal(state, principal, request)).await
}

async fn mcp_rpc_for_principal(
    state: AppState,
    principal: Principal,
    request: serde_json::Value,
) -> Result<Json<serde_json::Value>, ApiError> {
    let id = request
        .get("id")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let method = request
        .get("method")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let params = request
        .get("params")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));

    let result = match method {
        "initialize" => serde_json::json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "lanting", "version": env!("CARGO_PKG_VERSION")}
        }),
        "tools/list" => {
            authorize(&state, principal, Action::ReadSession)?;
            serde_json::json!({
                "tools": [
                    {
                        "name": "list_sessions",
                        "description": "List sessions in the caller's space",
                        "inputSchema": {"type": "object", "properties": {}}
                    },
                    {
                        "name": "search_knowledge",
                        "description": "Search the caller's knowledge base",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "query": {"type": "string"},
                                "collection_id": {"type": "string"},
                                "project_id": {"type": "string"},
                                "top_k": {"type": "integer"}
                            },
                            "required": ["query"]
                        }
                    }
                ]
            })
        }
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let text = match name {
                "list_sessions" => {
                    authorize(&state, principal, Action::ReadSession)?;
                    let sessions = state
                        .backend
                        .list_sessions(
                            principal.tenant_id,
                            principal.space_id,
                            SessionFilter::default(),
                        )
                        .await?;
                    serde_json::to_string(&sessions)
                        .map_err(|err| ApiError::internal(err.to_string()))?
                }
                "search_knowledge" => {
                    authorize(&state, principal, Action::ReadKnowledge)?;
                    let query = arguments
                        .get("query")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .trim()
                        .to_owned();
                    if query.is_empty() {
                        return Err(ApiError::bad_request(
                            "empty_query",
                            "search query must not be empty",
                        ));
                    }
                    let collection_id = arguments
                        .get("collection_id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|value| value.parse().ok());
                    let project_id = arguments
                        .get("project_id")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|value| value.parse().ok());
                    let top_k = arguments
                        .get("top_k")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(DEFAULT_TOP_K)
                        .clamp(1, MAX_TOP_K);
                    let hits = state
                        .backend
                        .search_knowledge(
                            principal.tenant_id,
                            principal.space_id,
                            KnowledgeSearchRequest {
                                query,
                                collection_id,
                                project_id,
                                top_k,
                            },
                        )
                        .await?;
                    serde_json::to_string(&hits)
                        .map_err(|err| ApiError::internal(err.to_string()))?
                }
                _ => {
                    return Ok(Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32601, "message": format!("unknown tool {name}")}
                    })));
                }
            };
            serde_json::json!({
                "content": [{"type": "text", "text": text}],
                "isError": false
            })
        }
        _ => {
            return Ok(Json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("unknown method {method}")}
            })));
        }
    };
    Ok(Json(serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })))
}

async fn mcp_principal(state: &AppState, headers: &HeaderMap) -> Result<Principal, ApiError> {
    let header = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if let Ok(principal) = state.auth.authenticate(header).await {
        return Ok(principal);
    }
    let token = header
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "missing token"))?;
    state
        .backend
        .authenticate_pat(token)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "invalid PAT"))
}

/// Query parameters of `GET /sessions`.
#[derive(Debug, Default, Deserialize)]
pub struct SessionQuery {
    /// Narrows the list to one project.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// `true` returns only the archived sessions, `false` and absent return
    /// only the live ones (the M0 behaviour).
    #[serde(default)]
    pub archived: Option<bool>,
    /// Page size, defaulting to 50 and clamped by the backend to 200.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Number of rows to skip.
    #[serde(default)]
    pub offset: Option<i64>,
}

/// `GET /sessions` — the sessions of the caller's space.
pub async fn list_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<SessionQuery>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;

    let sessions = state
        .backend
        .list_sessions(
            principal.tenant_id,
            principal.space_id,
            SessionFilter {
                project_id: query.project_id,
                archived: query.archived,
                limit: query.limit.unwrap_or(50),
                offset: query.offset.unwrap_or(0),
            },
        )
        .await?;

    Ok(Json(sessions))
}

/// `GET /sessions/locked` — locked conversations after PIN verification.
pub async fn list_locked_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    headers: HeaderMap,
    Query(query): Query<SessionQuery>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let token = headers
        .get(crate::LOCKED_CHAT_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "locked_chat_locked",
                "locked chat unlock token is required",
            )
        })?;
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
    let sessions = state
        .backend
        .list_locked_sessions(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &token_hash,
            query.limit.unwrap_or(50),
            query.offset.unwrap_or(0),
        )
        .await?;
    Ok(Json(sessions))
}

/// `GET /sessions/{id}/family` — the root conversation and its hidden branches.
pub async fn session_family(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<SessionFamilyView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .session_family(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// Request body of `POST /sessions`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateSessionRequest {
    /// Optional title; the client omits it for a new session.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional project the session belongs to.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Temporary chats are hidden from history and excluded from memory.
    #[serde(default)]
    pub temporary: bool,
    /// Shared group conversation.
    #[serde(default)]
    pub group_chat: bool,
    /// Space members to add to a group conversation.
    #[serde(default)]
    pub participant_user_ids: Vec<lanting_types::UserId>,
}

/// `POST /sessions` — creates a session in the caller's space.
pub async fn create_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<SessionView>), ApiError> {
    authorize(&state, principal, Action::CreateSession)?;

    let title = body.title.unwrap_or_default();
    let session = state
        .backend
        .create_session(
            principal.tenant_id,
            principal.space_id,
            crate::state::CreateSessionInput {
                title: title.trim(),
                project_id: body.project_id,
                temporary: body.temporary,
                group_chat: body.group_chat,
                participant_user_ids: &body.participant_user_ids,
                created_by_user_id: principal.user_id,
            },
        )
        .await?;

    Ok((StatusCode::CREATED, Json(session)))
}

/// Request body of `PATCH /sessions/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateSessionRequest {
    /// New title.
    #[serde(default)]
    pub title: Option<String>,
    /// New pinned flag.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// New archived flag.
    #[serde(default)]
    pub archived: Option<bool>,
    /// New project; `null` detaches the session from its project, omitting the
    /// field leaves it alone.
    #[serde(default, deserialize_with = "double_option")]
    pub project_id: Option<Option<ProjectId>>,
}

/// `PATCH /sessions/{id}` — applies a partial update to a session.
pub async fn update_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<UpdateSessionRequest>,
) -> Result<Json<SessionView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;

    let session = state
        .backend
        .update_session(
            principal.tenant_id,
            session_id,
            SessionPatch {
                title: body.title.map(|title| title.trim().to_owned()),
                pinned: body.pinned,
                archived: body.archived,
                project_id: body.project_id,
            },
        )
        .await?;

    Ok(Json(session))
}

/// `POST /sessions/{id}/lock` — locks a caller-owned conversation family.
pub async fn lock_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<SessionView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let session = state
        .backend
        .lock_session(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            session_id,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "session.lock",
        )
        .await;
    Ok(Json(session))
}

/// `POST /sessions/{id}/unlock` — removes the lock with a valid grant.
pub async fn unlock_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<SessionView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let session = state
        .backend
        .unlock_session(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            session_id,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "session.unlock",
        )
        .await;
    Ok(Json(session))
}

/// `GET /sessions/{id}/draft` — the caller's private composer draft.
pub async fn get_session_draft(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<SessionDraftView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .get_session_draft(
                principal.tenant_id,
                principal.space_id,
                session_id,
                principal.user_id,
            )
            .await?,
    ))
}

/// Request body of `PUT /sessions/{id}/draft`.
#[derive(Debug, Default, Deserialize)]
pub struct SaveSessionDraftRequest {
    /// Unsent composer text; an empty string clears the draft.
    #[serde(default)]
    pub text: String,
}

/// `PUT /sessions/{id}/draft` — saves or clears the caller's private draft.
pub async fn save_session_draft(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<SaveSessionDraftRequest>,
) -> Result<Json<SessionDraftView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if body.text.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_session_draft",
            "session draft cannot contain NUL characters",
        ));
    }
    if body.text.chars().count() > MAX_SESSION_DRAFT_CHARS {
        return Err(ApiError::bad_request(
            "session_draft_too_long",
            format!("session draft cannot exceed {MAX_SESSION_DRAFT_CHARS} characters"),
        ));
    }
    Ok(Json(
        state
            .backend
            .save_session_draft(
                principal.tenant_id,
                principal.space_id,
                session_id,
                principal.user_id,
                &body.text,
            )
            .await?,
    ))
}

/// `DELETE /sessions/{id}` — deletes a session and everything that hangs off
/// it.
pub async fn delete_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;

    state
        .backend
        .delete_session(principal.tenant_id, session_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /sessions/bulk`.
#[derive(Debug, Deserialize)]
pub struct BulkSessionsRequest {
    /// Archive, unarchive, pin, unpin, delete or move.
    pub action: SessionBulkAction,
    /// Explicit visible session ids.
    #[serde(default)]
    pub session_ids: Vec<SessionId>,
    /// Apply to all caller-owned ordinary root chats in the current space.
    #[serde(default)]
    pub all: bool,
    /// Optional project filter when `all` is true.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Destination project for `move`; `null` detaches sessions.
    #[serde(default, deserialize_with = "double_option")]
    pub target_project_id: Option<Option<ProjectId>>,
    /// Must be `DELETE_ALL` for an all-sessions delete.
    #[serde(default)]
    pub confirm: Option<String>,
}

/// `POST /sessions/bulk` — archives, restores, pins, deletes or moves chats
/// atomically.
pub async fn bulk_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<BulkSessionsRequest>,
) -> Result<Json<SessionBulkResultView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    match (body.action, body.target_project_id.is_some()) {
        (SessionBulkAction::Move, false) => {
            return Err(ApiError::bad_request(
                "invalid_session_bulk_target",
                "target_project_id is required for move",
            ));
        }
        (SessionBulkAction::Move, true) => {}
        (_, true) => {
            return Err(ApiError::bad_request(
                "invalid_session_bulk_target",
                "target_project_id is only valid for move",
            ));
        }
        (_, false) => {}
    }
    if body.all && !body.session_ids.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_session_bulk_scope",
            "session_ids and all cannot be combined",
        ));
    }
    if !body.all && body.session_ids.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_session_bulk_scope",
            "provide session_ids or set all=true",
        ));
    }
    if !body.all && body.project_id.is_some() {
        return Err(ApiError::bad_request(
            "invalid_session_bulk_scope",
            "project_id is only valid with all=true",
        ));
    }
    if body.all
        && matches!(
            body.action,
            SessionBulkAction::Pin | SessionBulkAction::Unpin
        )
    {
        return Err(ApiError::bad_request(
            "invalid_session_bulk_action",
            "pin and unpin require explicit session_ids",
        ));
    }
    if body.all
        && body.action == SessionBulkAction::Delete
        && body.confirm.as_deref() != Some("DELETE_ALL")
    {
        return Err(ApiError::bad_request(
            "bulk_delete_confirmation_required",
            "confirm must be DELETE_ALL to delete every owned chat",
        ));
    }
    if body.session_ids.len() > 200 {
        return Err(ApiError::bad_request(
            "too_many_sessions",
            "session_ids must contain at most 200 entries",
        ));
    }
    let mut unique_ids = Vec::with_capacity(body.session_ids.len());
    for id in body.session_ids {
        if !unique_ids.contains(&id) {
            unique_ids.push(id);
        }
    }
    let result = state
        .backend
        .bulk_sessions(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            SessionBulkInput {
                action: body.action,
                session_ids: (!body.all).then_some(unique_ids),
                project_id: body.project_id,
                target_project_id: body.target_project_id,
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &format!("session.bulk.{}", body.action.as_str()),
        )
        .await;
    Ok(Json(result))
}

/// Query parameters of `GET /sessions/{id}/messages`.
#[derive(Debug, Default, Deserialize)]
pub struct MessageQuery {
    /// Maximum number of newest messages to return.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Return messages strictly older than this message id.
    #[serde(default)]
    pub before: Option<MessageId>,
}

/// Query parameters of `GET /sessions/{id}/turns`.
#[derive(Debug, Default, Deserialize)]
pub struct TurnQuery {
    /// Maximum number of newest turns to return.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Return turns strictly older than this user message.
    #[serde(default)]
    pub before: Option<MessageId>,
}

/// `GET /sessions/{id}/messages` — restores the recent transcript of a
/// session in chronological order.
pub async fn list_messages(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Query(query): Query<MessageQuery>,
) -> Result<Json<Vec<Message>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let limit = query.limit.unwrap_or(200);
    let rows = match query.before {
        Some(before) => {
            state
                .backend
                .list_messages_before(
                    principal.tenant_id,
                    principal.space_id,
                    session_id,
                    before,
                    limit,
                )
                .await?
        }
        None => {
            state
                .backend
                .list_messages(principal.tenant_id, principal.space_id, session_id, limit)
                .await?
        }
    };
    Ok(Json(rows))
}

/// `GET /sessions/{id}/turns` — returns user-authored turns and the exact
/// session-wide turn count.
pub async fn list_session_turns(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Query(query): Query<TurnQuery>,
) -> Result<Json<SessionTurnPageView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let limit = query.limit.unwrap_or(100);
    let page = state
        .backend
        .list_session_turns(
            principal.tenant_id,
            principal.space_id,
            session_id,
            query.before,
            limit,
        )
        .await?;
    Ok(Json(page))
}

/// Request body of `POST /sessions/{id}/prediction`.
#[derive(Debug, Default, Deserialize)]
pub struct PredictionRequest {
    /// Optional model selector used to generate the prediction.
    #[serde(default)]
    pub model: Option<String>,
}

/// `POST /sessions/{id}/prediction` — suggests the user's likely next message.
pub async fn predict_session_message(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<PredictionRequest>,
) -> Result<Json<PredictionView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let model = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    Ok(Json(
        state
            .backend
            .predict_session_message(principal.tenant_id, principal.space_id, session_id, model)
            .await?,
    ))
}

/// `GET /sessions/{id}/participants` — participants of a group conversation.
pub async fn list_session_participants(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<SessionParticipantView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_session_participants(principal.tenant_id, session_id)
            .await?,
    ))
}

/// Whether text explicitly addresses the built-in assistant in a group chat.
fn contains_chatgpt_mention(text: &str) -> bool {
    const NEEDLE: &str = "@chatgpt";

    let normalized = text.to_ascii_lowercase();
    normalized.match_indices(NEEDLE).any(|(start, _)| {
        let before = normalized[..start].chars().next_back();
        let after = normalized[start + NEEDLE.len()..].chars().next();
        !before.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            && !after.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

/// Response of `POST /sessions/{id}/messages`.
#[derive(Debug, Serialize)]
pub struct CreateSessionMessageResponse {
    /// Persisted human message when no assistant run was requested.
    pub message: Option<Message>,
    /// Run started by an explicit `@ChatGPT` mention.
    pub run: Option<RunView>,
}

/// `POST /sessions/{id}/messages` — stores a group message and only starts a
/// run when the text explicitly mentions `@ChatGPT`.
pub async fn create_session_message(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateRunRequest>,
) -> Result<(StatusCode, Json<CreateSessionMessageResponse>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;

    if body.input.kind != "text" {
        return Err(ApiError::bad_request(
            "unsupported_input",
            format!("unsupported input type {:?}", body.input.kind),
        ));
    }
    let participants = state
        .backend
        .list_session_participants(principal.tenant_id, session_id)
        .await?;
    if participants.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_group_chat",
            "messages can only be sent to group chats",
        ));
    }
    if !participants
        .iter()
        .any(|participant| participant.user_id == principal.user_id)
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "not_group_participant",
            "user is not a participant in this group chat",
        ));
    }

    let triggers_run = contains_chatgpt_mention(&body.input.text);
    if triggers_run {
        authorize(&state, principal, Action::CreateRun)?;
    }
    let parts = build_run_parts(&state, principal, &body.input.text, body.attachments).await?;

    if triggers_run {
        enforce_quota(&state, principal).await?;
        let budget = parse_run_budget(
            body.reasoning_effort.as_deref(),
            body.mode.as_deref(),
            body.permission_mode.as_deref(),
            body.max_steps,
            None,
            &body.mcp_accounts,
            &body.knowledge_collection_ids,
        )?;
        let selected_model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
        let run = state
            .backend
            .create_run(
                principal.tenant_id,
                principal.space_id,
                session_id,
                &parts,
                RunOptions {
                    model: selected_model,
                    agent_id: body.agent_id,
                    budget,
                    actor_user_id: Some(principal.user_id),
                },
            )
            .await?;
        return Ok((
            StatusCode::CREATED,
            Json(CreateSessionMessageResponse {
                message: None,
                run: Some(run),
            }),
        ));
    }

    let message = state
        .backend
        .append_group_message(
            principal.tenant_id,
            principal.space_id,
            session_id,
            &parts,
            principal.user_id,
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionMessageResponse {
            message: Some(message),
            run: None,
        }),
    ))
}

/// `GET /sessions/{id}/reads` — latest read position of group participants.
pub async fn list_session_read_cursors(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<SessionReadCursorView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_session_read_cursors(principal.tenant_id, session_id)
            .await?,
    ))
}

/// Request body of `POST /sessions/{id}/reads`.
#[derive(Debug, Deserialize)]
pub struct MarkSessionReadRequest {
    /// Latest message visible to the caller.
    pub message_id: MessageId,
}

/// `POST /sessions/{id}/reads` — advances the caller's group read position.
pub async fn mark_session_read(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<MarkSessionReadRequest>,
) -> Result<Json<SessionReadCursorView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .mark_session_read(
                principal.tenant_id,
                session_id,
                principal.user_id,
                body.message_id,
            )
            .await?,
    ))
}

/// Request body of `POST /sessions/{id}/participants`.
#[derive(Debug, Deserialize)]
pub struct AddParticipantsRequest {
    /// Space members to add.
    pub user_ids: Vec<lanting_types::UserId>,
}

/// `POST /sessions/{id}/participants` — adds members to a group conversation.
pub async fn add_session_participants(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<AddParticipantsRequest>,
) -> Result<Json<Vec<SessionParticipantView>>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .add_session_participants(principal.tenant_id, session_id, &body.user_ids)
            .await?,
    ))
}

/// `DELETE /sessions/{id}/participants/{user_id}` — removes one participant.
pub async fn remove_session_participant(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((session_id, user_id)): Path<(SessionId, lanting_types::UserId)>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let removed = state
        .backend
        .remove_session_participant(principal.tenant_id, session_id, user_id)
        .await?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("participant not found"))
    }
}

/// `GET /sessions/{id}/message-authors` — user attribution per message.
pub async fn list_message_authors(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<MessageAuthorView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_message_authors(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// Query parameters of `GET /sessions/{id}/export`.
#[derive(Debug, Default, Deserialize)]
pub struct ExportQuery {
    /// `markdown` (default) or `json`.
    #[serde(default)]
    pub format: Option<String>,
}

/// `GET /sessions/{id}/export` — renders the full transcript as a downloadable
/// Markdown or JSON document.
pub async fn export_session(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Query(query): Query<ExportQuery>,
) -> Result<Response, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let format = query
        .format
        .as_deref()
        .unwrap_or("markdown")
        .trim()
        .to_ascii_lowercase();
    let data = state
        .backend
        .export_session(principal.tenant_id, principal.space_id, session_id)
        .await?;
    let (content_type, extension, body) = match format.as_str() {
        "markdown" | "md" => (
            "text/markdown; charset=utf-8",
            "md",
            render_session_markdown(&data),
        ),
        "json" => (
            "application/json; charset=utf-8",
            "json",
            serde_json::to_string_pretty(&data)
                .map_err(|error| ApiError::internal(error.to_string()))?,
        ),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_export_format",
                "format must be markdown or json",
            ));
        }
    };
    let disposition = format!(
        "attachment; filename=\"session-{}.{}\"",
        data.session.id, extension
    );
    Ok((
        [
            (CONTENT_TYPE, content_type),
            (CONTENT_DISPOSITION, disposition.as_str()),
        ],
        body,
    )
        .into_response())
}

fn render_session_markdown(data: &SessionExportData) -> String {
    let mut out = String::new();
    let title = if data.session.title.trim().is_empty() {
        data.session.id.to_string()
    } else {
        data.session.title.clone()
    };
    out.push_str(&format!(
        "# {title}\n\n- Session: `{}`\n- Created: {}\n- Updated: {}\n\n",
        data.session.id,
        data.session.created_at.to_rfc3339(),
        data.session.updated_at.to_rfc3339()
    ));
    for message in &data.messages {
        let heading = match message.role {
            MessageRole::System => "System",
            MessageRole::User => "User",
            MessageRole::Assistant => "Assistant",
            MessageRole::Tool => "Tool",
        };
        out.push_str(&format!("## {heading}\n\n"));
        for part in &message.parts {
            match part {
                Part::Text { text } => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Part::Reasoning { text } => {
                    out.push_str("<details>\n<summary>Reasoning</summary>\n\n");
                    out.push_str(text);
                    out.push_str("\n\n</details>\n\n");
                }
                Part::ToolCall { id, name, args } => {
                    out.push_str(&format!(
                        "> **tool.call** `{name}` (`{id}`): `{}`\n\n",
                        serde_json::to_string(args).unwrap_or_default()
                    ));
                }
                Part::ToolResult {
                    id,
                    content,
                    is_error,
                } => {
                    out.push_str(&format!(
                        "> **tool.result** `{id}`{}: {content}\n\n",
                        if *is_error { " (error)" } else { "" }
                    ));
                }
                Part::Image { url } => {
                    out.push_str(&format!("![image]({url})\n\n"));
                }
                Part::Video { url } => {
                    out.push_str(&format!("[video]({url})\n\n"));
                }
                Part::File { name, url, mime } => {
                    out.push_str(&format!("[{name}]({url}) ({mime})\n\n"));
                }
                Part::Attachment { name, mime, text } => {
                    out.push_str(&format!(
                        "<details>\n<summary>Attachment: {name} ({mime})</summary>\n\n{text}\n\n</details>\n\n"
                    ));
                }
            }
        }
    }
    out
}

/// `GET /sessions/{id}/feedback` — the caller's message ratings.
pub async fn list_message_feedback(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<MessageFeedbackView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_message_feedback(
                principal.tenant_id,
                principal.space_id,
                session_id,
                principal.user_id,
            )
            .await?,
    ))
}

/// Request body of `PUT /messages/{id}/feedback`.
#[derive(Debug, Default, Deserialize)]
pub struct MessageFeedbackRequest {
    /// `"up"`, `"down"`, or `null` to clear the rating.
    #[serde(default, deserialize_with = "double_option")]
    pub rating: Option<Option<String>>,
    /// Optional explanation.
    #[serde(default)]
    pub reason: Option<String>,
}

/// `PUT /messages/{id}/feedback` — create, replace, or clear a rating.
pub async fn set_message_feedback(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(message_id): Path<MessageId>,
    Json(body): Json<MessageFeedbackRequest>,
) -> Result<Json<Option<MessageFeedbackView>>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let rating = match body.rating {
        None => {
            return Err(ApiError::bad_request(
                "missing_rating",
                "rating is required (up, down, or null)",
            ));
        }
        Some(Some(value)) => match value.trim().to_ascii_lowercase().as_str() {
            "up" => Some(1),
            "down" => Some(-1),
            other => {
                return Err(ApiError::bad_request(
                    "invalid_rating",
                    format!("unsupported feedback rating {other:?}"),
                ));
            }
        },
        Some(None) => None,
    };
    let reason = body.reason.unwrap_or_default();
    if reason.chars().count() > 500 {
        return Err(ApiError::bad_request(
            "feedback_reason_too_long",
            "feedback reason must be at most 500 characters",
        ));
    }
    Ok(Json(
        state
            .backend
            .set_message_feedback(
                principal.tenant_id,
                principal.space_id,
                message_id,
                principal.user_id,
                rating,
                reason.trim(),
            )
            .await?,
    ))
}

/// Request body of `POST /sessions/{id}/shares`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateSessionShareRequest {
    /// Optional lifetime in hours.
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

fn hash_share_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn valid_share_token(token: &str) -> bool {
    (32..=128).contains(&token.len()) && token.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn share_expiry(expires_in_hours: Option<u32>) -> Result<Option<DateTime<Utc>>, ApiError> {
    match expires_in_hours {
        Some(0) => Err(ApiError::bad_request(
            "invalid_share_expiry",
            "expires_in_hours must be positive",
        )),
        Some(hours) if hours > 24 * 365 => Err(ApiError::bad_request(
            "invalid_share_expiry",
            "share links may last at most one year",
        )),
        Some(hours) => Ok(Some(Utc::now() + Duration::hours(i64::from(hours)))),
        None => Ok(None),
    }
}

/// `POST /sessions/{id}/shares` — create a read-only public link.
pub async fn create_session_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateSessionShareRequest>,
) -> Result<(StatusCode, Json<CreatedSessionShareView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let expires_at = share_expiry(body.expires_in_hours)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = hash_share_token(&token);
    let share = state
        .backend
        .create_session_share(
            principal.tenant_id,
            principal.space_id,
            session_id,
            principal.user_id,
            &token_hash,
            expires_at,
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedSessionShareView {
            share,
            path: format!("/shares/{token}"),
            token,
        }),
    ))
}

/// `GET /sessions/{id}/shares` — share metadata for one session.
pub async fn list_session_shares(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<SessionShareView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_session_shares(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// `DELETE /shares/{id}` — revoke a share link.
pub async fn revoke_session_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(share_id): Path<Uuid>,
) -> Result<Json<SessionShareView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .revoke_session_share(principal.tenant_id, principal.space_id, share_id)
            .await?,
    ))
}

/// `GET /shares/{token}` — unauthenticated read-only HTML transcript.
pub async fn public_session_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let view = resolve_public_share(&state, &token).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_share(&view, &token)),
    )
        .into_response())
}

/// `GET /shares/{token}/json` — the same privacy-filtered transcript as JSON.
pub async fn public_session_share_json(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let view = resolve_public_share(&state, &token).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(view)).into_response())
}

/// `POST /shares/{token}/fork` — copies a shared transcript into the caller's
/// active space so the conversation can continue with a new run.
pub async fn fork_session_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(token): Path<String>,
) -> Result<(StatusCode, Json<SessionView>), ApiError> {
    authorize(&state, principal, Action::CreateSession)?;
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("shared conversation not found"));
    }
    let session = state
        .backend
        .fork_session_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &hash_share_token(&token),
        )
        .await?
        .ok_or_else(|| ApiError::not_found("shared conversation not found"))?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "session.share.fork",
        )
        .await;
    Ok((StatusCode::CREATED, Json(session)))
}

/// `GET /media/{token}` — unauthenticated generated media by bearer token.
///
/// Tokens are 256-bit random secrets; only their SHA-256 digests are stored,
/// mirroring read-only share links.
pub async fn public_generated_media(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("generated media not found"));
    }
    let Some(media) = state
        .backend
        .generated_media(&hash_share_token(&token))
        .await?
    else {
        return Err(ApiError::not_found("generated media not found"));
    };
    let content_type = HeaderValue::from_str(&media.mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    Ok((
        [
            (CONTENT_TYPE, content_type),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=86400"),
            ),
            (
                axum::http::header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        media.bytes,
    )
        .into_response())
}

/// Query of `GET /media`.
#[derive(Debug, Deserialize)]
pub struct MediaQuery {
    /// Restrict the listing to one conversation.
    pub session_id: Option<SessionId>,
    /// Maximum number of items (1..=200, default 50).
    pub limit: Option<i64>,
}

/// `GET /media` — generated media library of the active space.
///
/// Each item gets a fresh token-scoped URL; the original message URL keeps
/// working. Requires `ReadSession`.
pub async fn list_generated_media(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<MediaQuery>,
) -> Result<Json<Vec<MediaItemView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    Ok(Json(
        state
            .backend
            .list_generated_media(
                principal.tenant_id,
                principal.space_id,
                query.session_id,
                limit,
            )
            .await?,
    ))
}

const MAX_PROMPT_TITLE_CHARS: usize = 200;
const MAX_PROMPT_BODY_CHARS: usize = 20_000;

/// `GET /prompts` — the caller's saved prompts in the active space.
pub async fn list_prompts(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<PromptView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_prompts(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Body of `POST /prompts`.
#[derive(Debug, Deserialize)]
pub struct CreatePromptRequest {
    /// Short title.
    pub title: String,
    /// Prompt body.
    pub body: String,
}

fn validate_prompt_fields(title: Option<&str>, body: Option<&str>) -> Result<(), ApiError> {
    if let Some(title) = title {
        let length = title.trim().chars().count();
        if length == 0 || length > MAX_PROMPT_TITLE_CHARS {
            return Err(ApiError::bad_request(
                "invalid_prompt_title",
                format!("prompt title must be 1..={MAX_PROMPT_TITLE_CHARS} characters"),
            ));
        }
    }
    if let Some(body) = body {
        let length = body.trim().chars().count();
        if length == 0 || length > MAX_PROMPT_BODY_CHARS {
            return Err(ApiError::bad_request(
                "invalid_prompt_body",
                format!("prompt body must be 1..={MAX_PROMPT_BODY_CHARS} characters"),
            ));
        }
    }
    Ok(())
}

/// `POST /prompts` — saves a prompt for the caller.
pub async fn create_prompt(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreatePromptRequest>,
) -> Result<(StatusCode, Json<PromptView>), ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    validate_prompt_fields(Some(&body.title), Some(&body.body))?;
    let prompt = state
        .backend
        .create_prompt(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            body.title.trim(),
            body.body.trim(),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(prompt)))
}

/// Body of `PATCH /prompts/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdatePromptRequest {
    /// New title.
    #[serde(default)]
    pub title: Option<String>,
    /// New body.
    #[serde(default)]
    pub body: Option<String>,
}

/// `PATCH /prompts/{id}` — edits one of the caller's saved prompts.
pub async fn update_prompt(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(prompt_id): Path<Uuid>,
    Json(body): Json<UpdatePromptRequest>,
) -> Result<Json<PromptView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    if body.title.is_none() && body.body.is_none() {
        return Err(ApiError::bad_request(
            "empty_prompt_patch",
            "at least one prompt field is required",
        ));
    }
    validate_prompt_fields(body.title.as_deref(), body.body.as_deref())?;
    let title = body.title.as_deref().map(str::trim);
    let body_text = body.body.as_deref().map(str::trim);
    Ok(Json(
        state
            .backend
            .update_prompt(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                prompt_id,
                title,
                body_text,
            )
            .await?,
    ))
}

/// `DELETE /prompts/{id}` — deletes one of the caller's saved prompts.
pub async fn delete_prompt(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(prompt_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    state
        .backend
        .delete_prompt(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            prompt_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /audio/speech`.
#[derive(Debug, Deserialize)]
pub struct SynthesizeSpeechRequest {
    /// Text to speak.
    pub input: String,
    /// Optional speech model override.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional voice override.
    #[serde(default)]
    pub voice: Option<String>,
    /// Optional audio format (`mp3`, `wav`, `opus`, `aac`, `flac`, `pcm`).
    #[serde(default)]
    pub format: Option<String>,
    /// Conversation the clip belongs to, when known.
    #[serde(default)]
    pub session_id: Option<SessionId>,
}

/// `POST /audio/speech` — synthesize speech and store it as token-scoped media.
pub async fn synthesize_speech(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<SynthesizeSpeechRequest>,
) -> Result<Json<SpeechClip>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let input = normalize_speech_input(
        &body.input,
        body.model.as_deref(),
        body.voice.as_deref(),
        body.format.as_deref(),
    )
    .map_err(|message| ApiError::bad_request("invalid_speech_request", message))?;
    let clip = state
        .backend
        .synthesize_speech(
            principal.tenant_id,
            principal.space_id,
            body.session_id,
            input,
        )
        .await?;
    Ok(Json(clip))
}

async fn resolve_public_share(
    state: &AppState,
    token: &str,
) -> Result<PublicSessionShareView, ApiError> {
    if !valid_share_token(token) {
        return Err(ApiError::not_found("shared conversation not found"));
    }
    state
        .backend
        .public_session_share(&hash_share_token(token))
        .await?
        .ok_or_else(|| ApiError::not_found("shared conversation not found"))
}

fn render_public_share(view: &PublicSessionShareView, token: &str) -> String {
    let title = escape_html(&view.title);
    let mut body = String::new();
    for message in &view.messages {
        let role = if message.role == "user" {
            "You"
        } else {
            "Lanting"
        };
        body.push_str(&format!(
            "<article class=\"message {}\"><h2>{role}</h2><pre>{}</pre></article>",
            escape_html(&message.role),
            escape_html(&message.text)
        ));
    }
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex,nofollow\"><title>{title} · Lanting</title><style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}main{{max-width:860px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:28px;margin:0 0 28px}}article{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:14px 0}}article.user{{background:#eef4ff;border-color:#d6e4ff}}h2{{font-size:13px;text-transform:uppercase;letter-spacing:.04em;color:#6b7280;margin:0 0 10px}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;margin:0;font:inherit}}.continue{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:16px 20px;margin:24px 0}}code{{display:block;overflow-wrap:anywhere;background:#f3f4f6;padding:10px;border-radius:6px;font:13px/1.4 ui-monospace,monospace}}footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main><h1>{title}</h1><section class=\"continue\"><h2>Continue this chat</h2><p>Open Lanting, choose Import share, and paste this token or URL.</p><code>{token}</code></section>{body}<footer>Shared from Lanting. Tool calls, reasoning and account details are omitted.</footer></main></body></html>",
        token = escape_html(token),
    )
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `GET /tasks` — scheduled tasks of the active space.
pub async fn list_tasks(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ScheduledTaskView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let tasks = state
        .backend
        .list_tasks(principal.tenant_id, principal.space_id)
        .await?;
    Ok(Json(
        tasks
            .into_iter()
            .filter(|task| task.source_kind != "connector")
            .collect(),
    ))
}

/// Request body of `POST /tasks`.
#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    /// Human-readable name.
    pub name: String,
    /// Prompt sent on each execution.
    pub prompt: String,
    /// Schedule kind; defaults to interval for backward compatibility.
    #[serde(default = "default_task_schedule_kind")]
    pub schedule_kind: String,
    /// Recurrence interval in minutes.
    #[serde(default)]
    pub interval_minutes: Option<i32>,
    /// IANA timezone; defaults to UTC.
    #[serde(default)]
    pub timezone: Option<String>,
    /// Local wall-clock run time in `HH:MM` format.
    #[serde(default)]
    pub run_time: Option<String>,
    /// ISO weekdays (1=Monday..7=Sunday).
    #[serde(default)]
    pub weekdays: Vec<u8>,
    /// Monthly day (1..31).
    #[serde(default)]
    pub day_of_month: Option<u8>,
    /// One-time absolute RFC3339 timestamp.
    #[serde(default)]
    pub run_at: Option<String>,
    /// Optional model override.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional project for generated sessions.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Optional existing session to append runs to.
    #[serde(default)]
    pub session_id: Option<SessionId>,
    /// Whether the task starts enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_task_schedule_kind() -> String {
    "interval".to_owned()
}

fn validate_task_fields(name: Option<&str>, prompt: Option<&str>) -> Result<(), ApiError> {
    if let Some(name) = name {
        let length = name.trim().chars().count();
        if length == 0 || length > 120 {
            return Err(ApiError::bad_request(
                "invalid_task_name",
                "task name must be 1..=120 characters",
            ));
        }
    }
    if let Some(prompt) = prompt {
        let length = prompt.trim().chars().count();
        if length == 0 || length > 8_000 {
            return Err(ApiError::bad_request(
                "invalid_task_prompt",
                "task prompt must be 1..=8000 characters",
            ));
        }
    }
    Ok(())
}

fn parse_task_run_time(raw: &str) -> Result<chrono::NaiveTime, ApiError> {
    chrono::NaiveTime::parse_from_str(raw.trim(), "%H:%M")
        .or_else(|_| chrono::NaiveTime::parse_from_str(raw.trim(), "%H:%M:%S"))
        .map_err(|_| {
            ApiError::bad_request(
                "invalid_task_run_time",
                "run_time must use HH:MM or HH:MM:SS",
            )
        })
}

fn parse_task_run_at(raw: &str) -> Result<DateTime<Utc>, ApiError> {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|value| value.with_timezone(&Utc))
        .map_err(|_| {
            ApiError::bad_request(
                "invalid_task_run_at",
                "run_at must be an RFC3339 timestamp with an offset",
            )
        })
}

fn normalize_task_weekdays(days: &[u8]) -> Result<Vec<u8>, ApiError> {
    let mut normalized = days.to_vec();
    normalized.sort_unstable();
    normalized.dedup();
    if normalized.iter().any(|day| !(1..=7).contains(day)) {
        return Err(ApiError::bad_request(
            "invalid_task_weekdays",
            "weekdays must use ISO values 1 (Monday) through 7 (Sunday)",
        ));
    }
    Ok(normalized)
}

fn validate_task_schedule(
    schedule: &lanting_store::schedule::ScheduleSpec,
) -> Result<(), ApiError> {
    lanting_store::schedule::validate_schedule(schedule)
        .map_err(|message| ApiError::bad_request("invalid_task_schedule", message))
}

/// `POST /tasks` — create a recurring prompt.
pub async fn create_task(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateTaskRequest>,
) -> Result<(StatusCode, Json<ScheduledTaskView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    validate_task_fields(Some(&body.name), Some(&body.prompt))?;
    let schedule_kind = lanting_store::schedule::ScheduleKind::from_db(&body.schedule_kind)
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_task_schedule",
                format!("unknown schedule_kind `{}`", body.schedule_kind),
            )
        })?;
    let timezone = body.timezone.unwrap_or_else(|| "UTC".to_owned());
    lanting_store::schedule::parse_timezone(&timezone)
        .map_err(|message| ApiError::bad_request("invalid_task_timezone", message))?;
    let run_time = body
        .run_time
        .as_deref()
        .map(parse_task_run_time)
        .transpose()?;
    let weekdays = normalize_task_weekdays(&body.weekdays)?;
    let run_at = body.run_at.as_deref().map(parse_task_run_at).transpose()?;
    let schedule = lanting_store::schedule::ScheduleSpec {
        kind: schedule_kind,
        timezone,
        interval_minutes: body.interval_minutes,
        run_time,
        weekdays,
        day_of_month: body.day_of_month,
        run_at,
    };
    validate_task_schedule(&schedule)?;
    let model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
    let task = state
        .backend
        .create_task(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewTaskInput {
                name: body.name.trim().to_owned(),
                prompt: body.prompt.trim().to_owned(),
                model,
                project_id: body.project_id,
                session_id: body.session_id,
                agent_id: None,
                schedule_kind: schedule_kind.as_db().to_owned(),
                source_kind: "task".to_owned(),
                interval_minutes: body.interval_minutes,
                timezone: schedule.timezone,
                run_time: schedule.run_time,
                weekdays: schedule.weekdays,
                day_of_month: schedule.day_of_month,
                run_at: schedule.run_at,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(task)))
}

/// Request body of `PATCH /tasks/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateTaskRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub model: Option<Option<String>>,
    #[serde(default)]
    pub schedule_kind: Option<String>,
    #[serde(default)]
    pub interval_minutes: Option<i32>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub run_time: Option<String>,
    #[serde(default)]
    pub weekdays: Option<Vec<u8>>,
    #[serde(default)]
    pub day_of_month: Option<u8>,
    #[serde(default)]
    pub run_at: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `PATCH /tasks/{id}` — edit, pause, or resume a scheduled task.
pub async fn update_task(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
    Json(body): Json<UpdateTaskRequest>,
) -> Result<Json<ScheduledTaskView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    validate_task_fields(body.name.as_deref(), body.prompt.as_deref())?;
    if let Some(kind) = body.schedule_kind.as_deref()
        && lanting_store::schedule::ScheduleKind::from_db(kind).is_none()
    {
        return Err(ApiError::bad_request(
            "invalid_task_schedule",
            format!("unknown schedule_kind `{kind}`"),
        ));
    }
    if let Some(timezone) = body.timezone.as_deref() {
        lanting_store::schedule::parse_timezone(timezone)
            .map_err(|message| ApiError::bad_request("invalid_task_timezone", message))?;
    }
    let run_time = body
        .run_time
        .as_deref()
        .map(parse_task_run_time)
        .transpose()?;
    let weekdays = body
        .weekdays
        .as_deref()
        .map(normalize_task_weekdays)
        .transpose()?;
    let run_at = body.run_at.as_deref().map(parse_task_run_at).transpose()?;
    let model = match body.model {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) if raw.trim().is_empty() => Some(None),
        Some(Some(raw)) => Some(resolve_run_model(&state, principal, Some(&raw)).await?),
    };
    let task = state
        .backend
        .update_task(
            principal.tenant_id,
            principal.space_id,
            task_id,
            TaskPatch {
                name: body.name.map(|value| value.trim().to_owned()),
                prompt: body.prompt.map(|value| value.trim().to_owned()),
                model,
                agent_id: None,
                schedule_kind: body.schedule_kind,
                interval_minutes: body.interval_minutes,
                timezone: body.timezone,
                run_time,
                weekdays,
                day_of_month: body.day_of_month,
                run_at,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok(Json(task))
}

/// `DELETE /tasks/{id}` — delete a scheduled task.
pub async fn delete_task(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    state
        .backend
        .delete_task(principal.tenant_id, principal.space_id, task_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /tasks/{id}/run-now` — make the task due for the next worker scan.
pub async fn trigger_task(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
) -> Result<Json<ScheduledTaskView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .trigger_task(principal.tenant_id, principal.space_id, task_id)
            .await?,
    ))
}

/// `POST /tasks/{id}/webhook` — create or rotate the task's webhook URL.
pub async fn create_task_webhook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
) -> Result<(StatusCode, Json<CreatedTaskWebhookView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = hash_share_token(&token);
    let webhook = state
        .backend
        .create_task_webhook(
            principal.tenant_id,
            principal.space_id,
            task_id,
            principal.user_id,
            &token_hash,
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedTaskWebhookView {
            webhook,
            path: format!("/task-webhooks/{token}"),
            token,
        }),
    ))
}

/// `DELETE /tasks/{id}/webhook` — revoke the task's active webhook URL.
pub async fn revoke_task_webhook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
) -> Result<Json<TaskWebhookView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .revoke_task_webhook(
                principal.tenant_id,
                principal.space_id,
                task_id,
                principal.user_id,
            )
            .await?,
    ))
}

/// `POST /task-webhooks/{token}` — public webhook trigger for one task.
pub async fn trigger_task_webhook(
    State(state): State<AppState>,
    Path(token): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Task webhook not found"));
    }
    if body.len() > 16 * 1024 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "webhook_payload_too_large",
            "webhook payload must be at most 16 KiB",
        ));
    }
    let payload = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice::<serde_json::Value>(&body).map_err(|_| {
            ApiError::bad_request("invalid_webhook_payload", "webhook body must be valid JSON")
        })?
    };
    let triggered = state
        .backend
        .trigger_task_webhook(&hash_share_token(&token), &payload)
        .await?;
    if !triggered {
        return Err(ApiError::not_found("Task webhook not found"));
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({"accepted": true})),
    ))
}

/// Request body of `POST /connectors`.
#[derive(Debug, Deserialize)]
pub struct CreateConnectorRequest {
    /// Connector display name.
    pub name: String,
    /// Prompt template sent to the bound Agent.
    pub prompt: String,
    /// Optional Agent to run; omitted uses the space default.
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    /// Optional model override.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional project for generated sessions.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Whether the connector accepts triggers.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Request body of `PATCH /connectors/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateConnectorRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub agent_id: Option<Option<AgentId>>,
    #[serde(default, deserialize_with = "double_option")]
    pub model: Option<Option<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// A connector plus its one-time webhook token.
#[derive(Debug, Serialize)]
pub struct CreatedConnectorView {
    pub connector: ScheduledTaskView,
    pub webhook: CreatedTaskWebhookView,
}

fn connector_webhook_token() -> (String, String) {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let hash = hash_share_token(&token);
    (token, hash)
}

async fn find_connector(
    state: &AppState,
    principal: Principal,
    connector_id: Uuid,
) -> Result<ScheduledTaskView, ApiError> {
    state
        .backend
        .list_tasks(principal.tenant_id, principal.space_id)
        .await?
        .into_iter()
        .find(|task| task.id == connector_id && task.source_kind == "connector")
        .ok_or_else(|| ApiError::not_found("connector not found"))
}

pub(crate) async fn validate_connector_agent(
    state: &AppState,
    principal: Principal,
    agent_id: Option<AgentId>,
) -> Result<(), ApiError> {
    let Some(agent_id) = agent_id else {
        return Ok(());
    };
    let agents = state
        .backend
        .list_agents(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    let agent = agents
        .into_iter()
        .find(|agent| agent.id == agent_id)
        .ok_or_else(|| ApiError::not_found(format!("agent {agent_id} not found")))?;
    if !agent.enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "agent_disabled",
            format!("agent {} is disabled", agent.name),
        ));
    }
    Ok(())
}

/// `GET /connectors` — custom data-source connectors of the active space.
pub async fn list_connectors(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ScheduledTaskView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let tasks = state
        .backend
        .list_tasks(principal.tenant_id, principal.space_id)
        .await?;
    Ok(Json(
        tasks
            .into_iter()
            .filter(|task| task.source_kind == "connector")
            .collect(),
    ))
}

/// `POST /connectors` — create a webhook connector bound to an Agent.
pub async fn create_connector(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateConnectorRequest>,
) -> Result<(StatusCode, Json<CreatedConnectorView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    validate_task_fields(Some(&body.name), Some(&body.prompt))?;
    validate_connector_agent(&state, principal, body.agent_id).await?;
    let model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
    let schedule = lanting_store::schedule::ScheduleSpec {
        kind: lanting_store::schedule::ScheduleKind::Webhook,
        timezone: "UTC".to_owned(),
        interval_minutes: None,
        run_time: None,
        weekdays: Vec::new(),
        day_of_month: None,
        run_at: None,
    };
    let connector = state
        .backend
        .create_task(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewTaskInput {
                name: body.name.trim().to_owned(),
                prompt: body.prompt.trim().to_owned(),
                model,
                project_id: body.project_id,
                session_id: None,
                agent_id: body.agent_id,
                schedule_kind: "webhook".to_owned(),
                source_kind: "connector".to_owned(),
                interval_minutes: None,
                timezone: schedule.timezone,
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
                enabled: body.enabled,
            },
        )
        .await?;
    let (token, token_hash) = connector_webhook_token();
    let webhook = state
        .backend
        .create_task_webhook(
            principal.tenant_id,
            principal.space_id,
            connector.id,
            principal.user_id,
            &token_hash,
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedConnectorView {
            connector,
            webhook: CreatedTaskWebhookView {
                webhook,
                path: format!("/connector-webhooks/{token}"),
                token,
            },
        }),
    ))
}

/// `PATCH /connectors/{id}` — update connector metadata and Agent binding.
pub async fn update_connector(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(connector_id): Path<Uuid>,
    Json(body): Json<UpdateConnectorRequest>,
) -> Result<Json<ScheduledTaskView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    find_connector(&state, principal, connector_id).await?;
    validate_task_fields(body.name.as_deref(), body.prompt.as_deref())?;
    let model = match body.model {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) if raw.trim().is_empty() => Some(None),
        Some(Some(raw)) => Some(resolve_run_model(&state, principal, Some(&raw)).await?),
    };
    if let Some(Some(agent_id)) = body.agent_id {
        validate_connector_agent(&state, principal, Some(agent_id)).await?;
    }
    let updated = state
        .backend
        .update_task(
            principal.tenant_id,
            principal.space_id,
            connector_id,
            TaskPatch {
                name: body.name.map(|value| value.trim().to_owned()),
                prompt: body.prompt.map(|value| value.trim().to_owned()),
                model,
                agent_id: body.agent_id,
                schedule_kind: None,
                interval_minutes: None,
                timezone: None,
                run_time: None,
                weekdays: None,
                day_of_month: None,
                run_at: None,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok(Json(updated))
}

/// `DELETE /connectors/{id}` — delete one connector.
pub async fn delete_connector(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(connector_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    find_connector(&state, principal, connector_id).await?;
    state
        .backend
        .delete_task(principal.tenant_id, principal.space_id, connector_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /connectors/{id}/rotate-token` — rotate a connector webhook URL.
pub async fn rotate_connector_token(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(connector_id): Path<Uuid>,
) -> Result<(StatusCode, Json<CreatedTaskWebhookView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    find_connector(&state, principal, connector_id).await?;
    let (token, token_hash) = connector_webhook_token();
    let webhook = state
        .backend
        .create_task_webhook(
            principal.tenant_id,
            principal.space_id,
            connector_id,
            principal.user_id,
            &token_hash,
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedTaskWebhookView {
            webhook,
            path: format!("/connector-webhooks/{token}"),
            token,
        }),
    ))
}

/// `POST /connectors/{id}/trigger` — queue one connector run immediately.
pub async fn trigger_connector(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(connector_id): Path<Uuid>,
) -> Result<Json<ScheduledTaskView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let connector = find_connector(&state, principal, connector_id).await?;
    if !connector.enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "connector_disabled",
            "enable the connector before triggering it",
        ));
    }
    Ok(Json(
        state
            .backend
            .trigger_task(principal.tenant_id, principal.space_id, connector_id)
            .await?,
    ))
}

/// Request body of `POST /tasks/{id}/shares`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateTaskShareRequest {
    /// Optional lifetime in hours.
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

/// `POST /tasks/{id}/shares` — create a revocable public task template link.
pub async fn create_task_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
    Json(body): Json<CreateTaskShareRequest>,
) -> Result<(StatusCode, Json<CreatedTaskShareView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let expires_at = share_expiry(body.expires_in_hours)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let share = state
        .backend
        .create_task_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            task_id,
            &hash_share_token(&token),
            expires_at,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "task.share.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(CreatedTaskShareView {
            share,
            path: format!("/task-shares/{token}"),
            token,
        }),
    ))
}

/// `GET /tasks/{id}/shares` — share metadata for one task.
pub async fn list_task_shares(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(task_id): Path<Uuid>,
) -> Result<Json<Vec<TaskShareView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_task_shares(principal.tenant_id, principal.space_id, task_id)
            .await?,
    ))
}

/// `DELETE /task-shares/{id}` — revoke a task share link.
pub async fn revoke_task_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(share_id): Path<Uuid>,
) -> Result<Json<TaskShareView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let share = state
        .backend
        .revoke_task_share(principal.tenant_id, principal.space_id, share_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "task.share.revoke",
        )
        .await;
    Ok(Json(share))
}

async fn resolve_public_task_share(
    state: &AppState,
    token: &str,
) -> Result<PublicTaskShareView, ApiError> {
    if !valid_share_token(token) {
        return Err(ApiError::not_found("Task share not found"));
    }
    state
        .backend
        .public_task_share(&hash_share_token(token))
        .await?
        .ok_or_else(|| ApiError::not_found("Task share not found"))
}

/// `GET /task-shares/{token}` — public HTML snapshot of a task template.
pub async fn public_task_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_task_share(&state, &token).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_task_share(&profile, &token)),
    )
        .into_response())
}

/// `GET /task-shares/{token}/json` — public task template JSON.
pub async fn public_task_share_json(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_task_share(&state, &token).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(profile)).into_response())
}

/// `POST /task-shares/{token}/import` — imports a task template into the
/// authenticated caller's active space.
pub async fn import_task_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(token): Path<String>,
) -> Result<(StatusCode, Json<ScheduledTaskView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Task share not found"));
    }
    let task = state
        .backend
        .import_task_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &hash_share_token(&token),
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "task.share.import",
        )
        .await;
    Ok((StatusCode::CREATED, Json(task)))
}

fn task_schedule_text(profile: &PublicTaskShareView) -> String {
    match profile.schedule_kind.as_str() {
        "webhook" => "Webhook triggered".to_owned(),
        "interval" => format!("Every {} minutes", profile.interval_minutes.unwrap_or(60)),
        "once" => profile
            .run_at
            .map(|run_at| format!("Once at {}", run_at.to_rfc3339()))
            .unwrap_or_else(|| "Once".to_owned()),
        "daily" => format!(
            "Daily at {} ({})",
            profile.run_time.as_deref().unwrap_or("09:00"),
            profile.timezone
        ),
        "weekdays" => format!(
            "Weekdays at {} ({})",
            profile.run_time.as_deref().unwrap_or("09:00"),
            profile.timezone
        ),
        "weekly" => format!(
            "Weekly on {:?} at {} ({})",
            profile.weekdays,
            profile.run_time.as_deref().unwrap_or("09:00"),
            profile.timezone
        ),
        "monthly" => format!(
            "Monthly on day {} at {} ({})",
            profile.day_of_month.unwrap_or(1),
            profile.run_time.as_deref().unwrap_or("09:00"),
            profile.timezone
        ),
        other => other.to_owned(),
    }
}

fn render_public_task_share(profile: &PublicTaskShareView, token: &str) -> String {
    let model = profile
        .model
        .as_deref()
        .filter(|model| !model.trim().is_empty())
        .map(|model| {
            format!(
                "<section><h2>Model</h2><p>{}</p></section>",
                escape_html(model)
            )
        })
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{name} · Lanting Tasks</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:820px;margin:0 auto;padding:40px 20px 72px}}.eyebrow{{color:#6b7280;font-size:13px;text-transform:uppercase;letter-spacing:.04em}}\
         h1{{font-size:32px;margin:8px 0 12px}}section{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         h2{{font-size:14px;margin:0 0 10px}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;margin:0;background:#111827;color:#f9fafb;padding:16px;border-radius:8px;font:14px/1.55 ui-monospace,monospace}}\
         footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main>\
         <p class=\"eyebrow\">Lanting Tasks · {schedule}</p><h1>{name}</h1>\
         <section><h2>Prompt</h2><pre>{prompt}</pre></section>{model}\
         <section><h2>Import task</h2><p>Open Lanting, choose Import, and paste this page URL.</p><pre>{token}</pre></section>\
         <footer>Shared from Lanting. Only this task template is included; account details, run history and webhook secrets remain private.</footer>\
         </main></body></html>",
        name = escape_html(&profile.name),
        schedule = escape_html(&task_schedule_text(profile)),
        prompt = escape_html(&profile.prompt),
        model = model,
        token = escape_html(token),
    )
}

/// Query of `GET /pulse`.
#[derive(Debug, Default, Deserialize)]
pub struct PulseQuery {
    /// Maximum number of digests to return.
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /pulse` — Pulse digests of the authenticated user, newest first.
pub async fn list_pulse(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<PulseQuery>,
) -> Result<Json<Vec<PulseDigestView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_pulse_digests(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                query.limit.unwrap_or(10),
            )
            .await?,
    ))
}

/// `POST /pulse/generate` — builds and stores a new Pulse digest.
pub async fn generate_pulse(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<PulseDigestView>, ApiError> {
    authorize(&state, principal, Action::CreateSession)?;
    Ok(Json(
        state
            .backend
            .generate_pulse_digest(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// `POST /pulse/{id}/read` — marks one Pulse digest read.
pub async fn mark_pulse_read(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<PulseDigestView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .mark_pulse_read(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                id,
            )
            .await?,
    ))
}

/// Query of `GET /notifications`.
#[derive(Debug, Default, Deserialize)]
pub struct NotificationQuery {
    /// Maximum number of notifications to return.
    #[serde(default)]
    pub limit: Option<i64>,
}

/// Query of `GET /activity`.
#[derive(Debug, Default, Deserialize)]
pub struct ActivityQuery {
    /// Maximum number of entries per activity section.
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /activity` — active runs, recent runs, watched tasks and reminders.
pub async fn get_activity(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ActivityQuery>,
) -> Result<Json<ActivityView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .get_activity(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                query.limit.unwrap_or(20),
            )
            .await?,
    ))
}

/// `GET /notifications` — in-app notifications of the authenticated user.
pub async fn list_notifications(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<NotificationQuery>,
) -> Result<Json<Vec<NotificationView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_notifications(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                query.limit.unwrap_or(50),
            )
            .await?,
    ))
}

/// `POST /notifications/{id}/read` — marks one notification read.
pub async fn mark_notification_read(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<NotificationView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .mark_notification_read(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                id,
            )
            .await?,
    ))
}

/// `POST /notifications/read-all` — marks every unread notification read.
pub async fn mark_all_notifications_read(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<serde_json::Value>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let changed = state
        .backend
        .mark_all_notifications_read(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    Ok(Json(serde_json::json!({ "updated": changed })))
}

pub(crate) const MAX_ARTIFACT_CONTENT_CHARS: usize = 500_000;

pub(crate) fn validate_artifact_fields(
    title: Option<&str>,
    language: Option<&str>,
    content: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(title) = title {
        let length = title.trim().chars().count();
        if length == 0 || length > 200 {
            return Err(ApiError::bad_request(
                "invalid_artifact_title",
                "artifact title must be 1..=200 characters",
            ));
        }
    }
    if let Some(language) = language
        && language.trim().chars().count() > 64
    {
        return Err(ApiError::bad_request(
            "invalid_artifact_language",
            "artifact language must be at most 64 characters",
        ));
    }
    if let Some(content) = content
        && content.chars().count() > MAX_ARTIFACT_CONTENT_CHARS
    {
        return Err(ApiError::bad_request(
            "artifact_too_large",
            format!("artifact content must be at most {MAX_ARTIFACT_CONTENT_CHARS} characters"),
        ));
    }
    Ok(())
}

/// `GET /sessions/{id}/artifacts` — editable canvas documents of a session.
pub async fn list_artifacts(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<ArtifactView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_artifacts(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// Query of `GET /artifacts`.
#[derive(Debug, Deserialize)]
pub struct ArtifactListQuery {
    /// Maximum number of recent artifacts to return.
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /artifacts` — recent canvas pages across the caller's space.
pub async fn list_space_artifacts(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ArtifactListQuery>,
) -> Result<Json<Vec<ArtifactView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let limit = query.limit.unwrap_or(100);
    Ok(Json(
        state
            .backend
            .list_space_artifacts(principal.tenant_id, principal.space_id, limit)
            .await?,
    ))
}

/// Request body of `POST /sessions/{id}/artifacts`.
#[derive(Debug, Deserialize)]
pub struct CreateArtifactRequest {
    /// Display title.
    pub title: String,
    /// `document`, `code` or `presentation`.
    #[serde(default)]
    pub kind: Option<String>,
    /// Language or syntax hint.
    #[serde(default)]
    pub language: Option<String>,
    /// Initial content.
    pub content: String,
    /// Source chat message.
    #[serde(default)]
    pub message_id: Option<MessageId>,
}

/// `POST /sessions/{id}/artifacts` — save a new canvas artifact.
pub async fn create_artifact(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateArtifactRequest>,
) -> Result<(StatusCode, Json<ArtifactView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let kind = body.kind.unwrap_or_else(|| "document".to_owned());
    if !matches!(kind.as_str(), "document" | "code" | "presentation") {
        return Err(ApiError::bad_request(
            "invalid_artifact_kind",
            "artifact kind must be document, code or presentation",
        ));
    }
    let language = body.language.unwrap_or_default();
    validate_artifact_fields(Some(&body.title), Some(&language), Some(&body.content))?;
    let artifact = state
        .backend
        .create_artifact(
            principal.tenant_id,
            principal.space_id,
            session_id,
            principal.user_id,
            NewArtifactInput {
                title: body.title.trim().to_owned(),
                kind,
                language: language.trim().to_owned(),
                content: body.content,
                message_id: body.message_id,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(artifact)))
}

/// `GET /artifacts/{id}` — load one canvas artifact.
pub async fn get_artifact(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<Json<ArtifactView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .get_artifact(principal.tenant_id, principal.space_id, artifact_id)
            .await?,
    ))
}

/// Request body of `PATCH /artifacts/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateArtifactRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
}

/// `PATCH /artifacts/{id}` — edit an artifact and bump its version.
pub async fn update_artifact(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
    Json(body): Json<UpdateArtifactRequest>,
) -> Result<Json<ArtifactView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if body.title.is_none() && body.language.is_none() && body.content.is_none() {
        return Err(ApiError::bad_request(
            "empty_artifact_patch",
            "at least one artifact field is required",
        ));
    }
    validate_artifact_fields(
        body.title.as_deref(),
        body.language.as_deref(),
        body.content.as_deref(),
    )?;
    let artifact = state
        .backend
        .update_artifact(
            principal.tenant_id,
            principal.space_id,
            artifact_id,
            ArtifactPatch {
                title: body.title.map(|value| value.trim().to_owned()),
                language: body.language.map(|value| value.trim().to_owned()),
                content: body.content,
                user_id: Some(principal.user_id),
            },
        )
        .await?;
    Ok(Json(artifact))
}

const MAX_ARTIFACT_COMMENT_CHARS: usize = 4_000;

/// Request body of `POST /artifacts/{id}/comments`.
#[derive(Debug, Deserialize)]
pub struct CreateArtifactCommentRequest {
    pub body: String,
}

/// Result of creating one comment, including a run triggered by `@ChatGPT`.
#[derive(Debug, Serialize)]
pub struct CreateArtifactCommentResponse {
    pub comment: ArtifactCommentView,
    pub triggered_run_id: Option<RunId>,
}

/// Request body of `PATCH /artifacts/{id}/comments/{comment_id}`.
#[derive(Debug, Deserialize)]
pub struct ResolveArtifactCommentRequest {
    pub resolved: bool,
}

/// `GET /artifacts/{id}/comments` — comments on one canvas page.
pub async fn list_artifact_comments(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<Json<Vec<ArtifactCommentView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_artifact_comments(principal.tenant_id, principal.space_id, artifact_id)
            .await?,
    ))
}

/// `POST /artifacts/{id}/comments` — adds a comment and triggers a run on `@ChatGPT`.
pub async fn create_artifact_comment(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
    Json(body): Json<CreateArtifactCommentRequest>,
) -> Result<(StatusCode, Json<CreateArtifactCommentResponse>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let comment_body = body.body.trim();
    if comment_body.is_empty() || comment_body.chars().count() > MAX_ARTIFACT_COMMENT_CHARS {
        return Err(ApiError::bad_request(
            "invalid_comment_body",
            format!("comment must be 1..={MAX_ARTIFACT_COMMENT_CHARS} characters"),
        ));
    }
    let comment = state
        .backend
        .create_artifact_comment(
            principal.tenant_id,
            principal.space_id,
            artifact_id,
            principal.user_id,
            comment_body,
        )
        .await?;
    let triggered_run_id = if comment_body.to_ascii_lowercase().contains("@chatgpt") {
        let artifact = state
            .backend
            .get_artifact(principal.tenant_id, principal.space_id, artifact_id)
            .await
            .ok();
        if let Some(artifact) = artifact {
            let prompt = format!(
                "A collaborator commented on canvas artifact {} (\"{}\", version {}):\n{}\n\nUse the `artifact` tool with action \"get\" to read the current artifact, apply the requested changes, then call `artifact` with action \"update\" using the full revised content. Preserve unrelated content and reply with a concise summary.",
                artifact.id, artifact.title, artifact.version, comment_body
            );
            let parts = vec![Part::Text { text: prompt }];
            state
                .backend
                .create_run(
                    principal.tenant_id,
                    principal.space_id,
                    artifact.session_id,
                    &parts,
                    RunOptions {
                        model: None,
                        agent_id: None,
                        budget: None,
                        actor_user_id: Some(principal.user_id),
                    },
                )
                .await
                .ok()
                .map(|run| run.id)
        } else {
            None
        }
    } else {
        None
    };
    Ok((
        StatusCode::CREATED,
        Json(CreateArtifactCommentResponse {
            comment,
            triggered_run_id,
        }),
    ))
}

/// `PATCH /artifacts/{id}/comments/{comment_id}` — resolves or reopens a comment.
pub async fn resolve_artifact_comment(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((artifact_id, comment_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<ResolveArtifactCommentRequest>,
) -> Result<Json<ArtifactCommentView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .resolve_artifact_comment(
                principal.tenant_id,
                principal.space_id,
                artifact_id,
                comment_id,
                body.resolved,
                principal.user_id,
            )
            .await?,
    ))
}

/// `DELETE /artifacts/{id}/comments/{comment_id}` — removes a comment.
pub async fn delete_artifact_comment(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((artifact_id, comment_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    state
        .backend
        .delete_artifact_comment(
            principal.tenant_id,
            principal.space_id,
            artifact_id,
            comment_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /artifacts/{id}/versions` — stored revisions, newest first.
pub async fn list_artifact_versions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<Json<Vec<ArtifactVersionView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_artifact_versions(principal.tenant_id, principal.space_id, artifact_id)
            .await?,
    ))
}

/// `POST /artifacts/{id}/versions/{version}/restore` — restores an earlier
/// revision as a new latest version.
pub async fn restore_artifact_version(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((artifact_id, version)): Path<(Uuid, i32)>,
) -> Result<Json<ArtifactView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if version <= 0 {
        return Err(ApiError::bad_request(
            "invalid_artifact_version",
            "artifact version must be positive",
        ));
    }
    let artifact = state
        .backend
        .restore_artifact_version(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            artifact_id,
            version,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "artifact.version.restore",
        )
        .await;
    Ok(Json(artifact))
}

/// Query of the collaborative artifact WebSocket.
#[derive(Debug, Deserialize)]
pub struct CollabQuery {
    /// Bearer token for platforms whose WebSocket constructor takes no headers.
    pub token: Option<String>,
    /// Active workspace space.
    pub space: Option<SpaceId>,
}

/// `GET /artifacts/{id}/collab` — real-time collaborative editing WebSocket.
///
/// Authentication accepts `Authorization: Bearer <token>` or `?token=`, as the
/// terminal socket does. `ReadSession` is enough to watch; sending edits
/// requires `WriteSession`.
pub async fn artifact_collab(
    State(state): State<AppState>,
    Path(artifact_id): Path<Uuid>,
    Query(query): Query<CollabQuery>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let authorization = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            query
                .token
                .as_deref()
                .map(|token| format!("Bearer {token}"))
        });
    let principal = state
        .auth
        .authenticate_with_space(authorization.as_deref(), query.space)
        .await
        .map_err(|err| match err {
            AuthError::Misconfigured => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
            ),
            AuthError::MissingToken | AuthError::InvalidToken => {
                ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", err.to_string())
            }
            AuthError::ProviderUnavailable => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "auth_unavailable",
                err.to_string(),
            ),
            AuthError::MembershipRequired | AuthError::Forbidden => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
            AuthError::PasswordChangeRequired | AuthError::SetupRequired => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
        })?;
    authorize(&state, principal, Action::ReadSession)?;
    let artifact = state
        .backend
        .get_artifact(principal.tenant_id, principal.space_id, artifact_id)
        .await?;
    let can_write = state
        .backend
        .artifact_can_write(principal.tenant_id, principal.space_id, artifact_id)
        .await?;
    let ws = ws.map_err(|rejection| {
        let status = rejection.status();
        ApiError::new(status, "upgrade_required", rejection.body_text())
    })?;
    let hub = state.collab.clone();
    Ok(ws
        .on_upgrade(move |socket| {
            crate::state::scope_actor(
                principal,
                crate::collab::serve(socket, state, principal, artifact, can_write, hub),
            )
        })
        .into_response())
}

/// `DELETE /artifacts/{id}` — delete a canvas artifact.
pub async fn delete_artifact(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    state
        .backend
        .delete_artifact(principal.tenant_id, principal.space_id, artifact_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Default lifetime of a Canvas download ticket in seconds.
const ARTIFACT_EXPORT_DEFAULT_SECONDS: u32 = 300;
/// Minimum lifetime of a Canvas download ticket in seconds.
const ARTIFACT_EXPORT_MIN_SECONDS: u32 = 30;
/// Maximum lifetime of a Canvas download ticket in seconds.
const ARTIFACT_EXPORT_MAX_SECONDS: u32 = 600;

/// Request body of `POST /artifacts/{id}/exports`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateArtifactExportRequest {
    /// `original` (default) or `json`.
    #[serde(default)]
    pub format: Option<String>,
    /// Ticket lifetime in seconds, 30..=600.
    #[serde(default)]
    pub expires_in_seconds: Option<u32>,
}

fn normalize_artifact_export_format(raw: Option<&str>) -> Result<String, ApiError> {
    let format = raw.unwrap_or("original").trim().to_ascii_lowercase();
    match format.as_str() {
        "original" | "json" => Ok(format),
        _ => Err(ApiError::bad_request(
            "invalid_artifact_export_format",
            "artifact export format must be original or json",
        )),
    }
}

fn artifact_export_expiry(seconds: Option<u32>) -> Result<DateTime<Utc>, ApiError> {
    let seconds = seconds.unwrap_or(ARTIFACT_EXPORT_DEFAULT_SECONDS);
    if !(ARTIFACT_EXPORT_MIN_SECONDS..=ARTIFACT_EXPORT_MAX_SECONDS).contains(&seconds) {
        return Err(ApiError::bad_request(
            "invalid_artifact_export_expiry",
            format!(
                "expires_in_seconds must be between {ARTIFACT_EXPORT_MIN_SECONDS} and {ARTIFACT_EXPORT_MAX_SECONDS}"
            ),
        ));
    }
    Ok(Utc::now() + Duration::seconds(i64::from(seconds)))
}

fn artifact_language_extension(language: &str) -> Option<&'static str> {
    let normalized = language.trim().to_ascii_lowercase();
    match normalized.split_whitespace().next().unwrap_or_default() {
        "markdown" | "md" | "mdx" => Some("md"),
        "rust" | "rs" => Some("rs"),
        "typescript" | "ts" => Some("ts"),
        "typescriptreact" | "tsx" => Some("tsx"),
        "javascript" | "js" => Some("js"),
        "javascriptreact" | "jsx" => Some("jsx"),
        "python" | "py" => Some("py"),
        "json" => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "html" | "htm" => Some("html"),
        "css" => Some("css"),
        "scss" => Some("scss"),
        "sql" => Some("sql"),
        "go" | "golang" => Some("go"),
        "java" => Some("java"),
        "kotlin" | "kt" => Some("kt"),
        "swift" => Some("swift"),
        "c" => Some("c"),
        "cpp" | "c++" => Some("cpp"),
        "csharp" | "c#" => Some("cs"),
        "shell" | "sh" | "bash" | "zsh" => Some("sh"),
        "toml" => Some("toml"),
        "xml" => Some("xml"),
        "ruby" | "rb" => Some("rb"),
        "php" => Some("php"),
        "r" => Some("r"),
        "dart" => Some("dart"),
        "scala" => Some("scala"),
        "vue" => Some("vue"),
        "svelte" => Some("svelte"),
        "csv" => Some("csv"),
        "text" | "txt" | "plaintext" => Some("txt"),
        _ => None,
    }
}

fn artifact_export_extension(artifact: &ArtifactView) -> &'static str {
    artifact_language_extension(&artifact.language).unwrap_or_else(|| {
        if artifact.kind == "presentation" {
            "json"
        } else if artifact.kind == "document" {
            "md"
        } else {
            "txt"
        }
    })
}

fn artifact_export_mime(extension: &str) -> &'static str {
    match extension {
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "css" | "scss" => "text/css; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    }
}

fn sanitize_artifact_export_basename(title: &str) -> String {
    let mut cleaned = String::new();
    for character in title.trim().chars() {
        let safe = !character.is_control()
            && !matches!(
                character,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            );
        let next = if safe { character } else { '_' };
        if next.is_whitespace() {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
        } else {
            cleaned.push(next);
        }
    }
    let mut cleaned = cleaned
        .trim_matches(|character: char| character == '.' || character.is_whitespace())
        .chars()
        .take(80)
        .collect::<String>();
    while cleaned.ends_with('.') || cleaned.chars().last().is_some_and(char::is_whitespace) {
        cleaned.pop();
    }
    if cleaned.is_empty() {
        "artifact".to_owned()
    } else {
        cleaned
    }
}

fn artifact_export_metadata(
    artifact: &ArtifactView,
    format: &str,
) -> (String, &'static str, String) {
    let base = sanitize_artifact_export_basename(&artifact.title);
    match format {
        "json" => (
            format!("{base}.json"),
            "application/json; charset=utf-8",
            serde_json::to_string_pretty(artifact).unwrap_or_else(|_| "{}".to_owned()),
        ),
        _ => {
            let extension = artifact_export_extension(artifact);
            (
                format!("{base}.{extension}"),
                artifact_export_mime(extension),
                artifact.content.clone(),
            )
        }
    }
}

fn ascii_export_filename(filename: &str) -> String {
    filename
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn rfc5987_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(*byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// `POST /artifacts/{id}/exports` — mints a short-lived download ticket.
pub async fn create_artifact_export(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
    Json(body): Json<CreateArtifactExportRequest>,
) -> Result<(StatusCode, Json<ArtifactExportView>), ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let format = normalize_artifact_export_format(body.format.as_deref())?;
    let expires_at = artifact_export_expiry(body.expires_in_seconds)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = hash_share_token(&token);
    let artifact = state
        .backend
        .create_artifact_export(
            principal.tenant_id,
            principal.space_id,
            crate::state::ArtifactExportInput {
                user_id: principal.user_id,
                artifact_id,
                token_hash: &token_hash,
                format: &format,
                expires_at,
            },
        )
        .await?;
    let (filename, mime, _) = artifact_export_metadata(&artifact, &format);
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "artifact.export.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(ArtifactExportView {
            artifact_id,
            format,
            filename,
            mime: mime.to_owned(),
            path: format!("/artifact-exports/{token}"),
            expires_at,
        }),
    ))
}

/// `GET /artifact-exports/{token}` — downloads a Canvas artifact using a
/// short-lived bearer ticket.
pub async fn public_artifact_export(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Artifact export not found"));
    }
    let download = state
        .backend
        .public_artifact_export(&hash_share_token(&token))
        .await?
        .ok_or_else(|| ApiError::not_found("Artifact export not found"))?;
    let (filename, content_type, body) =
        artifact_export_metadata(&download.artifact, &download.format);
    let disposition = format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_export_filename(&filename),
        rfc5987_encode(&filename)
    );
    Ok((
        [
            (CONTENT_TYPE, content_type.to_owned()),
            (CONTENT_DISPOSITION, disposition),
            (CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        body,
    )
        .into_response())
}

/// Request body of `POST /artifacts/{id}/shares`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateArtifactShareRequest {
    /// Optional lifetime in hours.
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

/// `POST /artifacts/{id}/shares` — creates a revocable public Canvas link.
pub async fn create_artifact_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
    Json(body): Json<CreateArtifactShareRequest>,
) -> Result<(StatusCode, Json<CreatedArtifactShareView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let expires_at = share_expiry(body.expires_in_hours)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let share = state
        .backend
        .create_artifact_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            artifact_id,
            &hash_share_token(&token),
            expires_at,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "artifact.share.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(CreatedArtifactShareView {
            share,
            path: format!("/artifact-shares/{token}"),
            token,
        }),
    ))
}

/// `GET /artifacts/{id}/shares` — share metadata for one artifact.
pub async fn list_artifact_shares(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<Json<Vec<ArtifactShareView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_artifact_shares(principal.tenant_id, principal.space_id, artifact_id)
            .await?,
    ))
}

/// `DELETE /artifact-shares/{id}` — revokes an artifact share link.
pub async fn revoke_artifact_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(share_id): Path<Uuid>,
) -> Result<Json<ArtifactShareView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let share = state
        .backend
        .revoke_artifact_share(principal.tenant_id, principal.space_id, share_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "artifact.share.revoke",
        )
        .await;
    Ok(Json(share))
}

async fn resolve_public_artifact_share(
    state: &AppState,
    token: &str,
) -> Result<PublicArtifactShareView, ApiError> {
    if !valid_share_token(token) {
        return Err(ApiError::not_found("Artifact share not found"));
    }
    state
        .backend
        .public_artifact_share(&hash_share_token(token))
        .await?
        .ok_or_else(|| ApiError::not_found("Artifact share not found"))
}

/// `GET /artifact-shares/{token}` — public HTML view of a shared artifact.
pub async fn public_artifact_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_artifact_share(&state, &token).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_artifact_share(&profile, &token)),
    )
        .into_response())
}

/// `GET /artifact-shares/{token}/json` — public artifact snapshot.
pub async fn public_artifact_share_json(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_artifact_share(&state, &token).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(profile)).into_response())
}

/// `POST /artifact-shares/{token}/import` — imports a shared Canvas into a new
/// editable session and artifact in the caller's active space.
pub async fn import_artifact_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(token): Path<String>,
) -> Result<(StatusCode, Json<ImportedArtifactShareView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Artifact share not found"));
    }
    let imported = state
        .backend
        .import_artifact_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &hash_share_token(&token),
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "artifact.share.import",
        )
        .await;
    Ok((StatusCode::CREATED, Json(imported)))
}

fn render_public_artifact_share(profile: &PublicArtifactShareView, token: &str) -> String {
    let language = if profile.language.trim().is_empty() {
        String::new()
    } else {
        format!(" · {}", escape_html(&profile.language))
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{title} · Lanting Canvas</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:960px;margin:0 auto;padding:40px 20px 72px}}.eyebrow{{color:#6b7280;font-size:13px;text-transform:uppercase;letter-spacing:.04em}}\
         h1{{font-size:32px;margin:8px 0 12px}}article{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         pre{{white-space:pre-wrap;overflow-wrap:anywhere;margin:0;background:#111827;color:#f9fafb;padding:16px;border-radius:8px;font:14px/1.55 ui-monospace,monospace}}\
         code{{font:inherit}}section{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         h2{{font-size:14px;margin:0 0 10px}}footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main>\
         <p class=\"eyebrow\">Lanting Canvas · {kind}{language} · v{version}</p><h1>{title}</h1>\
         <article><pre><code>{content}</code></pre></article>\
         <section><h2>Import canvas</h2><p>Open Lanting, choose Import, and paste this page URL.</p><pre>{token}</pre></section>\
         <footer>Shared from Lanting. Only this artifact is included; chats, account details and collaboration presence remain private.</footer>\
         </main></body></html>",
        title = escape_html(&profile.title),
        kind = escape_html(&profile.kind),
        language = language,
        version = profile.version,
        content = escape_html(&profile.content),
        token = escape_html(token),
    )
}

/// Request body of `POST /artifacts/{id}/site`.
#[derive(Debug, Default, Deserialize)]
pub struct PublishSiteRequest {
    /// Optional title override; defaults to the artifact title.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional short description.
    #[serde(default)]
    pub description: Option<String>,
}

fn validate_site_fields(title: Option<&str>, description: Option<&str>) -> Result<(), ApiError> {
    if title.is_some_and(|value| value.trim().chars().count() > 200) {
        return Err(ApiError::bad_request(
            "invalid_site_title",
            "site title must be at most 200 characters",
        ));
    }
    if description.is_some_and(|value| value.trim().chars().count() > 1_000) {
        return Err(ApiError::bad_request(
            "invalid_site_description",
            "site description must be at most 1000 characters",
        ));
    }
    Ok(())
}

/// `GET /artifacts/{id}/site` — Site metadata for one artifact.
pub async fn get_artifact_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<Json<Option<SiteView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .get_artifact_site(principal.tenant_id, principal.space_id, artifact_id)
            .await?,
    ))
}

/// `POST /artifacts/{id}/site` — publish or update a Site from an artifact.
pub async fn publish_artifact_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
    Json(body): Json<PublishSiteRequest>,
) -> Result<Json<SiteView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    validate_site_fields(body.title.as_deref(), body.description.as_deref())?;
    let slug = Uuid::new_v4().simple().to_string();
    let site = state
        .backend
        .publish_site(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            PublishSiteInput {
                artifact_id,
                slug: &slug,
                title: body.title.as_deref(),
                description: body.description.as_deref(),
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "site.publish",
        )
        .await;
    Ok(Json(site))
}

/// `DELETE /artifacts/{id}/site` — unpublish the Site of one artifact.
pub async fn unpublish_artifact_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(artifact_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    state
        .backend
        .unpublish_site(principal.tenant_id, principal.space_id, artifact_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "site.unpublish",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /sites` — published Sites in the current space.
pub async fn list_sites(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<SiteView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_sites(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

async fn resolve_public_profile(
    state: &AppState,
    slug: &str,
) -> Result<PublicProfileView, ApiError> {
    if !is_valid_public_profile_slug(slug) {
        return Err(ApiError::not_found("Profile not found"));
    }
    state
        .backend
        .public_profile(slug)
        .await?
        .ok_or_else(|| ApiError::not_found("Profile not found"))
}

/// `GET /profiles/{slug}` — public HTML profile page.
pub async fn public_profile(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_profile(&state, &slug).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_profile(&profile)),
    )
        .into_response())
}

/// `GET /profiles/{slug}/json` — public profile metadata.
pub async fn public_profile_json(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_profile(&state, &slug).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(profile)).into_response())
}

fn render_public_profile(profile: &PublicProfileView) -> String {
    let bio = if profile.bio.trim().is_empty() {
        String::new()
    } else {
        format!("<p class=\"bio\">{}</p>", escape_html(&profile.bio))
    };
    let cards = if profile.sites.is_empty() {
        "<p class=\"empty\">No published Sites yet.</p>".to_owned()
    } else {
        profile
            .sites
            .iter()
            .map(|site| {
                let description = if site.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(
                        "<p class=\"description\">{}</p>",
                        escape_html(&site.description)
                    )
                };
                format!(
                    "<article class=\"site\"><p class=\"eyebrow\">{kind}</p>\
                     <h2><a href=\"/sites/{slug}\">{title}</a></h2>{description}\
                     <a class=\"open\" href=\"/sites/{slug}\">Open Site</a></article>",
                    kind = escape_html(&site.kind),
                    slug = escape_html(&site.slug),
                    title = escape_html(&site.title),
                    description = description,
                )
            })
            .collect::<Vec<_>>()
            .join("")
    };
    let summary = if profile.bio.trim().is_empty() {
        format!("{} on Lanting", profile.display_name)
    } else {
        profile.bio.chars().take(180).collect::<String>()
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"description\" content=\"{summary}\">\
         <meta property=\"og:title\" content=\"{display_name} · Lanting\">\
         <meta property=\"og:description\" content=\"{summary}\">\
         <meta property=\"og:type\" content=\"profile\"><title>{display_name} · Lanting</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:900px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:36px;margin:0 0 8px}}\
         .bio{{color:#4b5563;max-width:680px;white-space:pre-wrap}}.grid{{display:grid;gap:16px;grid-template-columns:repeat(auto-fit,minmax(240px,1fr))}}\
         .site{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px}}.site h2{{font-size:20px;margin:4px 0 8px}}\
         .eyebrow{{color:#6b7280;font-size:12px;text-transform:uppercase;margin:0}}\
         .description,.empty{{color:#6b7280}}a{{color:#2563eb;text-decoration:none}}a:hover{{text-decoration:underline}}\
         .open{{display:inline-block;margin-top:8px;font-size:14px}}footer{{color:#6b7280;font-size:13px;margin-top:32px}}</style></head>\
         <body><main><p class=\"eyebrow\">Lanting profile</p><h1>{display_name}</h1>{bio}\
         <section><h2>Featured Sites</h2><div class=\"grid\">{cards}</div></section>\
         <footer>Only this public profile and selected published Sites are shown. Conversations, email and account settings stay private.</footer>\
         </main></body></html>",
        display_name = escape_html(&profile.display_name),
        summary = escape_html(&summary),
        bio = bio,
        cards = cards,
    )
}

async fn resolve_public_site(state: &AppState, slug: &str) -> Result<PublicSiteView, ApiError> {
    if !valid_share_token(slug) {
        return Err(ApiError::not_found("Site not found"));
    }
    state
        .backend
        .public_site(slug)
        .await?
        .ok_or_else(|| ApiError::not_found("Site not found"))
}

/// `GET /sites/{slug}` — public HTML page for a published Site.
pub async fn public_site(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let site = resolve_public_site(&state, &slug).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_site(&site)),
    )
        .into_response())
}

/// `GET /sites/{slug}/json` — public snapshot of a published Site.
pub async fn public_site_json(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Response, ApiError> {
    let site = resolve_public_site(&state, &slug).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(site)).into_response())
}

/// `POST /sites/{slug}/remix` — clones a published Site into a new session and
/// editable Canvas artifact in the caller's current space.
pub async fn remix_site(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(slug): Path<String>,
) -> Result<(StatusCode, Json<ImportedArtifactShareView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    if !valid_share_token(&slug) {
        return Err(ApiError::not_found("Site not found"));
    }
    let imported = state
        .backend
        .remix_site(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &slug,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "site.remix",
        )
        .await;
    Ok((StatusCode::CREATED, Json(imported)))
}

fn render_public_site(site: &PublicSiteView) -> String {
    let looks_like_html = site
        .content
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("<!doctype html")
        || site
            .content
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("<html");
    if site.language.eq_ignore_ascii_case("html") || looks_like_html {
        return site.content.clone();
    }
    let description = if site.description.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<p class=\"description\">{}</p>",
            escape_html(&site.description)
        )
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{title}</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:900px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:32px;margin:0 0 8px}}\
         .description{{color:#6b7280;margin:0 0 20px}}article{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:20px}}\
         pre{{white-space:pre-wrap;overflow-wrap:anywhere;margin:0;font:15px/1.6 ui-monospace,monospace}}\
         footer{{color:#6b7280;font-size:13px;margin-top:28px}}a{{color:#2563eb}}</style></head><body><main>\
         <h1>{title}</h1>{description}<article><pre>{content}</pre></article>\
         <footer>Published with Lanting. Remix this site by importing this URL in Lanting: /sites/{slug}</footer>\
         </main></body></html>",
        title = escape_html(&site.title),
        description = description,
        content = escape_html(&site.content),
        slug = escape_html(&site.slug),
    )
}

/// Query parameters of `GET /sessions/search`.
#[derive(Debug, Default, Deserialize)]
pub struct SearchQuery {
    /// Title fragment to look for, matched case insensitively.
    #[serde(default)]
    pub q: String,
    /// Narrows the search to one project, like `GET /sessions`.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// `true` searches only the archived sessions, `false` and absent only the
    /// live ones, exactly like `GET /sessions`.
    #[serde(default)]
    pub archived: Option<bool>,
    /// Page size, defaulting to 50.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Number of rows to skip.
    #[serde(default)]
    pub offset: Option<i64>,
}

/// `GET /sessions/search?q=&project_id=&archived=` — case insensitive title
/// search, honouring the same project and archived filters as `GET /sessions`.
pub async fn search_sessions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;

    let sessions = state
        .backend
        .search_sessions(
            principal.tenant_id,
            principal.space_id,
            SessionFilter {
                project_id: query.project_id,
                archived: query.archived,
                limit: query.limit.unwrap_or(50),
                offset: query.offset.unwrap_or(0),
            },
            query.q.trim(),
        )
        .await?;

    Ok(Json(sessions))
}

/// Query of `GET /search`.
#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceSearchQuery {
    /// Search text matched across chats, projects, pages and files.
    #[serde(default)]
    pub q: String,
    /// Maximum number of results per section, defaulting to 8.
    #[serde(default)]
    pub limit: Option<i64>,
}

/// `GET /search?q=&limit=` — unified workspace search.
pub async fn search_workspace(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<WorkspaceSearchQuery>,
) -> Result<Json<WorkspaceSearchView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let q = query.q.trim();
    if q.chars().count() > 200 {
        return Err(ApiError::bad_request(
            "invalid_search_query",
            "search query must be at most 200 characters",
        ));
    }
    Ok(Json(
        state
            .backend
            .search_workspace(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                q,
                query.limit.unwrap_or(8),
            )
            .await?,
    ))
}

/// The `input` of a run, as `apps/client/src/api.ts` sends it.
#[derive(Debug, Deserialize)]
pub struct RunInput {
    /// Input kind; only `text` is understood.
    #[serde(rename = "type")]
    pub kind: String,
    /// The user's text.
    #[serde(default)]
    pub text: String,
}

/// One file or image attached to a chat turn.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunAttachmentInput {
    /// UTF-8 text read by the client picker.
    Text {
        name: String,
        mime: String,
        text: String,
    },
    /// An image URL or a bounded `data:image/...` URL.
    Image {
        name: String,
        mime: String,
        url: String,
    },
    /// A base64 encoded PDF or Office document extracted before the run.
    Document {
        name: String,
        mime: String,
        data_base64: String,
    },
    /// A base64 encoded audio file transcribed before the run.
    Audio {
        name: String,
        mime: String,
        data_base64: String,
    },
    /// A base64 encoded video understood through sampled frames and audio.
    Video {
        name: String,
        mime: String,
        data_base64: String,
    },
    /// A file previously uploaded to the caller's personal library.
    File { file_id: UserFileId },
}

/// Request body of `POST /sessions/{id}/runs`.
#[derive(Debug, Deserialize)]
pub struct CreateRunRequest {
    /// The user's input for this turn.
    pub input: RunInput,
    /// Optional model selected from `GET /models` (`provider:id` or plain id).
    #[serde(default)]
    pub model: Option<String>,
    /// Optional text/image attachments.
    #[serde(default)]
    pub attachments: Vec<RunAttachmentInput>,
    /// Optional custom agent (GPT) to run as.
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    /// Optional reasoning effort (`minimal`, `low`, `medium`, `high`).
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Approval policy for this run: `request`, `approve_for_me` or `full_access`.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Optional run mode (`chat` or `search`).
    #[serde(default)]
    pub mode: Option<String>,
    /// Existing durable goal this run advances.
    #[serde(default)]
    pub goal_id: Option<Uuid>,
    /// Optional MCP account overrides for this run.
    #[serde(default)]
    pub mcp_accounts: Vec<McpAccountSelection>,
    /// Optional knowledge collections scoped to this run.
    #[serde(default)]
    pub knowledge_collection_ids: Vec<CollectionId>,
    /// Maximum tool-loop steps; `0` or omitted removes the limit.
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// Optional client-local project workspace root for interactive runs.
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// One run-level MCP OAuth account selection.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct McpAccountSelection {
    /// MCP server whose connection should be used.
    pub server_id: McpServerId,
    /// Connected account identifier.
    pub connection_id: Uuid,
}

/// Request body of `POST /sessions/{id}/branches`.
#[derive(Debug, Deserialize)]
pub struct CreateBranchRequest {
    /// Messages strictly before this id are copied into the new session.
    #[serde(default)]
    pub before_message_id: Option<MessageId>,
    /// Replacement user input.
    pub input: RunInput,
    /// Optional model override.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional attachments on the replacement turn.
    #[serde(default)]
    pub attachments: Vec<RunAttachmentInput>,
    /// Optional custom agent (GPT) to run as.
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    /// Optional reasoning effort (`minimal`, `low`, `medium`, `high`).
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Approval policy for this run: `request`, `approve_for_me` or `full_access`.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Optional run mode (`chat` or `search`).
    #[serde(default)]
    pub mode: Option<String>,
    /// Optional MCP account overrides for this run.
    #[serde(default)]
    pub mcp_accounts: Vec<McpAccountSelection>,
    /// Optional knowledge collections scoped to this run.
    #[serde(default)]
    pub knowledge_collection_ids: Vec<CollectionId>,
    /// Maximum tool-loop steps; `0` or omitted removes the limit.
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// Optional client-local project workspace root for interactive runs.
    #[serde(default)]
    pub workspace_root: Option<String>,
}

const MAX_RUN_ATTACHMENTS: usize = 8;
const MAX_TEXT_ATTACHMENT_CHARS: usize = 200_000;
const MAX_TEXT_ATTACHMENTS_TOTAL_CHARS: usize = 500_000;
const MAX_DATA_IMAGE_URL_CHARS: usize = 4_000_000;
const MAX_DOCUMENT_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_AUDIO_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
const MAX_VIDEO_ATTACHMENT_BYTES: usize = crate::video::MAX_VIDEO_BYTES;
const MAX_USER_TEXT_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_USER_IMAGE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_USER_DOCUMENT_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_USER_AUDIO_FILE_BYTES: usize = 25 * 1024 * 1024;
const MAX_USER_VIDEO_FILE_BYTES: usize = crate::video::MAX_VIDEO_BYTES;

fn user_file_kind_and_limit(mime: &str) -> Option<(&'static str, usize)> {
    if matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        Some(("image", MAX_USER_IMAGE_FILE_BYTES))
    } else if is_audio_mime(mime) {
        Some(("audio", MAX_USER_AUDIO_FILE_BYTES))
    } else if is_video_mime(mime) {
        Some(("video", MAX_USER_VIDEO_FILE_BYTES))
    } else if is_extractable_document_mime(mime) || mime == "application/zip" {
        Some(("document", MAX_USER_DOCUMENT_FILE_BYTES))
    } else if is_text_mime(mime) {
        Some(("text", MAX_USER_TEXT_FILE_BYTES))
    } else {
        None
    }
}

fn user_file_max_bytes(kind: &str) -> usize {
    match kind {
        "text" => MAX_USER_TEXT_FILE_BYTES,
        "image" => MAX_USER_IMAGE_FILE_BYTES,
        "document" => MAX_USER_DOCUMENT_FILE_BYTES,
        "audio" => MAX_USER_AUDIO_FILE_BYTES,
        "video" => MAX_USER_VIDEO_FILE_BYTES,
        _ => 0,
    }
}

async fn build_run_parts(
    state: &AppState,
    principal: Principal,
    text: &str,
    attachments: Vec<RunAttachmentInput>,
) -> Result<Vec<Part>, ApiError> {
    if attachments.len() > MAX_RUN_ATTACHMENTS {
        return Err(ApiError::bad_request(
            "too_many_attachments",
            format!("at most {MAX_RUN_ATTACHMENTS} attachments are allowed"),
        ));
    }
    let mut parts = Vec::new();
    if !text.trim().is_empty() {
        parts.push(Part::Text {
            text: text.to_owned(),
        });
    }
    let mut total_text = 0usize;
    for attachment in attachments {
        match attachment {
            RunAttachmentInput::Text { name, mime, text } => {
                let name = name.trim();
                let mime = mime.trim().to_ascii_lowercase();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(ApiError::bad_request(
                        "invalid_attachment_name",
                        "attachment name must be 1..=200 characters",
                    ));
                }
                if !is_text_mime(&mime) {
                    return Err(ApiError::bad_request(
                        "unsupported_attachment_type",
                        format!("unsupported text attachment MIME type {mime:?}"),
                    ));
                }
                if text.chars().count() > MAX_TEXT_ATTACHMENT_CHARS {
                    return Err(ApiError::bad_request(
                        "attachment_too_large",
                        format!("text attachment exceeds {MAX_TEXT_ATTACHMENT_CHARS} characters"),
                    ));
                }
                total_text += text.chars().count();
                if total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
                    return Err(ApiError::bad_request(
                        "attachments_too_large",
                        format!(
                            "combined text attachments exceed {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
                        ),
                    ));
                }
                parts.push(Part::Attachment {
                    name: name.to_owned(),
                    mime,
                    text,
                });
            }
            RunAttachmentInput::Image { name, mime, url } => {
                let name = name.trim();
                let mime = mime.trim().to_ascii_lowercase();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(ApiError::bad_request(
                        "invalid_attachment_name",
                        "image name must be 1..=200 characters",
                    ));
                }
                if !mime.starts_with("image/") {
                    return Err(ApiError::bad_request(
                        "unsupported_attachment_type",
                        "image attachment must use an image/* MIME type",
                    ));
                }
                if !valid_image_url(&url) {
                    return Err(ApiError::bad_request(
                        "invalid_image_url",
                        "image must be an https URL or a bounded PNG/JPEG/WebP/GIF data URL",
                    ));
                }
                parts.push(Part::Image { url });
            }
            RunAttachmentInput::Document {
                name,
                mime,
                data_base64,
            } => {
                let name = name.trim();
                let mime = mime.trim().to_ascii_lowercase();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(ApiError::bad_request(
                        "invalid_attachment_name",
                        "document name must be 1..=200 characters",
                    ));
                }
                if !is_extractable_document_mime(&mime) {
                    return Err(ApiError::bad_request(
                        "unsupported_attachment_type",
                        format!("unsupported document attachment MIME type {mime:?}"),
                    ));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data_base64.trim())
                    .map_err(|err| {
                        ApiError::bad_request(
                            "invalid_attachment_data",
                            format!("document is not valid base64: {err}"),
                        )
                    })?;
                if bytes.len() > MAX_DOCUMENT_ATTACHMENT_BYTES {
                    return Err(ApiError::bad_request(
                        "attachment_too_large",
                        format!(
                            "document attachment exceeds {MAX_DOCUMENT_ATTACHMENT_BYTES} bytes"
                        ),
                    ));
                }
                let extract_mime = mime.clone();
                let extracted = tokio::task::spawn_blocking(move || {
                    lanting_knowledge::extract_text(&extract_mime, &bytes)
                })
                .await
                .map_err(|err| ApiError::internal(format!("attachment extraction failed: {err}")))?
                .map_err(|err| {
                    ApiError::bad_request("attachment_extract_failed", err.to_string())
                })?;
                let text = bounded_attachment_text(extracted);
                total_text += text.chars().count();
                if total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
                    return Err(ApiError::bad_request(
                        "attachments_too_large",
                        format!(
                            "combined attachment text exceeds {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
                        ),
                    ));
                }
                parts.push(Part::Attachment {
                    name: name.to_owned(),
                    mime,
                    text,
                });
            }
            RunAttachmentInput::Audio {
                name,
                mime,
                data_base64,
            } => {
                let name = name.trim();
                let mime = mime.trim().to_ascii_lowercase();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(ApiError::bad_request(
                        "invalid_attachment_name",
                        "audio name must be 1..=200 characters",
                    ));
                }
                if !is_audio_mime(&mime) {
                    return Err(ApiError::bad_request(
                        "unsupported_attachment_type",
                        format!("unsupported audio attachment MIME type {mime:?}"),
                    ));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data_base64.trim())
                    .map_err(|err| {
                        ApiError::bad_request(
                            "invalid_attachment_data",
                            format!("audio is not valid base64: {err}"),
                        )
                    })?;
                if bytes.is_empty() {
                    return Err(ApiError::bad_request(
                        "empty_attachment",
                        "audio attachment is empty",
                    ));
                }
                if bytes.len() > MAX_AUDIO_ATTACHMENT_BYTES {
                    return Err(ApiError::bad_request(
                        "attachment_too_large",
                        format!("audio attachment exceeds {MAX_AUDIO_ATTACHMENT_BYTES} bytes"),
                    ));
                }
                let transcript = state
                    .backend
                    .transcribe_audio(
                        principal.tenant_id,
                        principal.space_id,
                        AudioTranscriptionInput {
                            filename: name.to_owned(),
                            mime: mime.clone(),
                            bytes,
                        },
                    )
                    .await?;
                let text = bounded_attachment_text(transcript);
                total_text += text.chars().count();
                if total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
                    return Err(ApiError::bad_request(
                        "attachments_too_large",
                        format!(
                            "combined attachment text exceeds {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
                        ),
                    ));
                }
                parts.push(Part::Attachment {
                    name: name.to_owned(),
                    mime,
                    text,
                });
            }
            RunAttachmentInput::Video {
                name,
                mime,
                data_base64,
            } => {
                let name = name.trim();
                let mime = mime.trim().to_ascii_lowercase();
                if name.is_empty() || name.chars().count() > 200 {
                    return Err(ApiError::bad_request(
                        "invalid_attachment_name",
                        "video name must be 1..=200 characters",
                    ));
                }
                if !is_video_mime(&mime) {
                    return Err(ApiError::bad_request(
                        "unsupported_attachment_type",
                        format!("unsupported video attachment MIME type {mime:?}"),
                    ));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data_base64.trim())
                    .map_err(|err| {
                        ApiError::bad_request(
                            "invalid_attachment_data",
                            format!("video is not valid base64: {err}"),
                        )
                    })?;
                if bytes.is_empty() {
                    return Err(ApiError::bad_request(
                        "empty_attachment",
                        "video attachment is empty",
                    ));
                }
                if bytes.len() > MAX_VIDEO_ATTACHMENT_BYTES {
                    return Err(ApiError::bad_request(
                        "attachment_too_large",
                        format!("video attachment exceeds {MAX_VIDEO_ATTACHMENT_BYTES} bytes"),
                    ));
                }
                append_video_parts(
                    &mut parts,
                    &mut total_text,
                    state,
                    principal,
                    name.to_owned(),
                    mime,
                    bytes,
                )
                .await?;
            }
            RunAttachmentInput::File { file_id } => {
                let file = state
                    .backend
                    .get_user_file(
                        principal.tenant_id,
                        principal.space_id,
                        principal.user_id,
                        file_id,
                    )
                    .await?;
                let Some(store) = &state.object_store else {
                    return Err(ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "s3_disabled",
                        "object storage is required to attach library files",
                    ));
                };
                let bytes = store.get(&file.object_key).await.map_err(|err| {
                    ApiError::new(
                        StatusCode::BAD_GATEWAY,
                        "object_store_error",
                        err.to_string(),
                    )
                })?;
                if bytes.is_empty() {
                    return Err(ApiError::bad_request(
                        "empty_attachment",
                        "library file is empty",
                    ));
                }
                if bytes.len() > user_file_max_bytes(&file.kind) {
                    return Err(ApiError::bad_request(
                        "attachment_too_large",
                        "library file exceeds the supported size limit",
                    ));
                }
                match file.kind.as_str() {
                    "image" => {
                        let url = format!(
                            "data:{};base64,{}",
                            file.mime,
                            base64::engine::general_purpose::STANDARD.encode(&bytes)
                        );
                        parts.push(Part::Image { url });
                    }
                    "text" | "document" => {
                        if file.kind == "document" && file.mime == "application/zip" {
                            parts.push(Part::File {
                                name: file.name,
                                url: format!("/files/{}", file.id),
                                mime: file.mime,
                            });
                            continue;
                        }
                        let text = if file.kind == "text" {
                            String::from_utf8_lossy(&bytes).into_owned()
                        } else {
                            let extract_mime = file.mime.clone();
                            tokio::task::spawn_blocking(move || {
                                lanting_knowledge::extract_text(&extract_mime, &bytes)
                            })
                            .await
                            .map_err(|err| {
                                ApiError::internal(format!(
                                    "library attachment extraction failed: {err}"
                                ))
                            })?
                            .map_err(|err| {
                                ApiError::bad_request("attachment_extract_failed", err.to_string())
                            })?
                        };
                        let text = bounded_attachment_text(text);
                        total_text += text.chars().count();
                        if total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
                            return Err(ApiError::bad_request(
                                "attachments_too_large",
                                format!(
                                    "combined attachment text exceeds {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
                                ),
                            ));
                        }
                        parts.push(Part::Attachment {
                            name: file.name,
                            mime: file.mime,
                            text,
                        });
                    }
                    "audio" => {
                        let transcript = state
                            .backend
                            .transcribe_audio(
                                principal.tenant_id,
                                principal.space_id,
                                AudioTranscriptionInput {
                                    filename: file.name.clone(),
                                    mime: file.mime.clone(),
                                    bytes,
                                },
                            )
                            .await?;
                        let text = bounded_attachment_text(transcript);
                        total_text += text.chars().count();
                        if total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
                            return Err(ApiError::bad_request(
                                "attachments_too_large",
                                format!(
                                    "combined attachment text exceeds {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
                                ),
                            ));
                        }
                        parts.push(Part::Attachment {
                            name: file.name,
                            mime: file.mime,
                            text,
                        });
                    }
                    "video" => {
                        append_video_parts(
                            &mut parts,
                            &mut total_text,
                            state,
                            principal,
                            file.name,
                            file.mime,
                            bytes,
                        )
                        .await?;
                    }
                    _ => {
                        return Err(ApiError::bad_request(
                            "unsupported_attachment_type",
                            "library file has an unsupported kind",
                        ));
                    }
                }
            }
        }
    }
    if parts.is_empty() {
        return Err(ApiError::bad_request("empty_input", "input text is empty"));
    }
    Ok(parts)
}

fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-yaml"
                | "application/yaml"
                | "application/toml"
        )
}

fn is_extractable_document_mime(mime: &str) -> bool {
    matches!(
        mime,
        "application/pdf"
            | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            | "text/html"
    )
}

fn is_audio_mime(mime: &str) -> bool {
    matches!(
        mime,
        "audio/mpeg"
            | "audio/mp3"
            | "audio/wav"
            | "audio/x-wav"
            | "audio/mp4"
            | "audio/m4a"
            | "audio/x-m4a"
            | "audio/ogg"
            | "audio/webm"
            | "audio/flac"
            | "audio/aac"
    )
}

fn is_video_mime(mime: &str) -> bool {
    matches!(
        mime,
        "video/mp4"
            | "video/quicktime"
            | "video/webm"
            | "video/x-matroska"
            | "video/x-msvideo"
            | "video/mpeg"
            | "video/x-m4v"
            | "video/ogg"
    )
}

async fn append_video_parts(
    parts: &mut Vec<Part>,
    total_text: &mut usize,
    state: &AppState,
    principal: Principal,
    name: String,
    mime: String,
    bytes: Vec<u8>,
) -> Result<(), ApiError> {
    let processed = state.video_processor.process(&mime, &bytes).await?;
    let frames: Vec<String> = processed
        .frames
        .into_iter()
        .filter(|url| valid_image_url(url))
        .collect();
    if frames.is_empty() {
        return Err(ApiError::bad_request(
            "video_processing_failed",
            "video did not produce usable frames",
        ));
    }
    let mut lines = vec![format!("Video attachment: {name} ({mime})")];
    if let Some(duration) = processed.duration_seconds {
        lines.push(format!("Duration: {duration:.1}s"));
    }
    if let (Some(width), Some(height)) = (processed.width, processed.height) {
        lines.push(format!("Resolution: {width}x{height}"));
    }
    if let Some(audio) = processed.audio
        && let Ok(transcript) = state
            .backend
            .transcribe_audio(
                principal.tenant_id,
                principal.space_id,
                AudioTranscriptionInput {
                    filename: format!("{name}.mp3"),
                    mime: audio.mime,
                    bytes: audio.bytes,
                },
            )
            .await
    {
        let transcript = bounded_attachment_text(transcript);
        if !transcript.trim().is_empty() {
            lines.push(format!("Audio transcript:\n{transcript}"));
        }
    }
    lines.push(format!(
        "{} frames were sampled evenly across the video and attached as images.",
        frames.len()
    ));
    let text = bounded_attachment_text(lines.join("\n\n"));
    *total_text += text.chars().count();
    if *total_text > MAX_TEXT_ATTACHMENTS_TOTAL_CHARS {
        return Err(ApiError::bad_request(
            "attachments_too_large",
            format!(
                "combined attachment text exceeds {MAX_TEXT_ATTACHMENTS_TOTAL_CHARS} characters"
            ),
        ));
    }
    parts.push(Part::Attachment { name, mime, text });
    for url in frames {
        parts.push(Part::Image { url });
    }
    Ok(())
}

fn bounded_attachment_text(text: String) -> String {
    if text.chars().count() <= MAX_TEXT_ATTACHMENT_CHARS {
        return text;
    }
    let mut bounded: String = text.chars().take(MAX_TEXT_ATTACHMENT_CHARS).collect();
    bounded.push_str("\n\n[attachment text truncated]");
    bounded
}

fn valid_image_url(url: &str) -> bool {
    let url = url.trim();
    if url.starts_with("https://") {
        return url.len() <= 2_048;
    }
    if url.len() > MAX_DATA_IMAGE_URL_CHARS {
        return false;
    }
    [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/webp;base64,",
        "data:image/gif;base64,",
    ]
    .iter()
    .any(|prefix| url.starts_with(prefix))
}

/// Run preferences accepted when confirming or resuming a goal.
#[derive(Debug, Default, Deserialize)]
pub struct GoalRunRequest {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub agent_id: Option<lanting_store::AgentId>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub max_steps: Option<u32>,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub mcp_accounts: Vec<McpAccountSelection>,
    #[serde(default)]
    pub knowledge_collection_ids: Vec<CollectionId>,
}

async fn resolve_goal_run_options(
    state: &AppState,
    principal: Principal,
    request: GoalRunRequest,
) -> Result<RunOptions, ApiError> {
    let budget = parse_run_budget(
        request.reasoning_effort.as_deref(),
        Some("goal"),
        request.permission_mode.as_deref(),
        request.max_steps,
        request.workspace_root,
        &request.mcp_accounts,
        &request.knowledge_collection_ids,
    )?;
    let model = resolve_run_model(state, principal, request.model.as_deref()).await?;
    Ok(RunOptions {
        model,
        agent_id: request.agent_id,
        budget,
        actor_user_id: Some(principal.user_id),
    })
}

/// `GET /sessions/{id}/plans` — lists editable and confirmed plans.
pub async fn list_plans(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<PlanView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_plans(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// `PATCH /plans/{id}` — replaces an editable plan draft.
pub async fn update_plan(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(plan_id): Path<Uuid>,
    Json(input): Json<PlanInputView>,
) -> Result<Json<PlanView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .update_plan(principal.tenant_id, principal.space_id, plan_id, input)
            .await?,
    ))
}

/// `POST /plans/{id}/confirm` — confirms a snapshot and queues goal step 1.
pub async fn confirm_plan(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(plan_id): Path<Uuid>,
    Json(request): Json<GoalRunRequest>,
) -> Result<(StatusCode, Json<PlanGoalView>), ApiError> {
    authorize(&state, principal, Action::CreateRun)?;
    enforce_quota(&state, principal).await?;
    let options = resolve_goal_run_options(&state, principal, request).await?;
    let result = state
        .backend
        .confirm_plan(principal.tenant_id, principal.space_id, plan_id, options)
        .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

/// `GET /sessions/{id}/goals` — lists proposed, active, and archived goals.
pub async fn list_goals(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
) -> Result<Json<Vec<GoalView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state
            .backend
            .list_goals(principal.tenant_id, principal.space_id, session_id)
            .await?,
    ))
}

/// `PATCH /goals/{id}` — edits a proposal or pending steps of a paused goal.
pub async fn update_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
    Json(input): Json<GoalInputView>,
) -> Result<Json<GoalView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    Ok(Json(
        state
            .backend
            .update_goal(principal.tenant_id, principal.space_id, goal_id, input)
            .await?,
    ))
}

/// `POST /goals/{id}/start` — confirms a proposal and queues step 1.
pub async fn start_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
    Json(request): Json<GoalRunRequest>,
) -> Result<(StatusCode, Json<GoalView>), ApiError> {
    authorize(&state, principal, Action::CreateRun)?;
    enforce_quota(&state, principal).await?;
    let options = resolve_goal_run_options(&state, principal, request).await?;
    let goal = state
        .backend
        .start_goal(principal.tenant_id, principal.space_id, goal_id, options)
        .await?;
    Ok((StatusCode::CREATED, Json(goal)))
}

/// `POST /goals/{id}/resume` — resolves a pause or checkpoint and queues a run.
pub async fn resume_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
    Json(request): Json<GoalRunRequest>,
) -> Result<(StatusCode, Json<GoalView>), ApiError> {
    authorize(&state, principal, Action::CreateRun)?;
    enforce_quota(&state, principal).await?;
    let options = resolve_goal_run_options(&state, principal, request).await?;
    let goal = state
        .backend
        .resume_goal(principal.tenant_id, principal.space_id, goal_id, options)
        .await?;
    Ok((StatusCode::CREATED, Json(goal)))
}

/// `POST /goals/{id}/pause` — pauses automatic continuation.
pub async fn pause_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
) -> Result<Json<GoalView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let goal = state
        .backend
        .pause_goal(
            principal.tenant_id,
            principal.space_id,
            goal_id,
            principal.user_id,
        )
        .await?;
    if let Some(run_id) = goal.active_run_id {
        state.cancel.mark(run_id).await;
    }
    Ok(Json(goal))
}

/// `POST /goals/{id}/cancel` — permanently cancels a goal.
pub async fn cancel_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
) -> Result<Json<GoalView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let goal = state
        .backend
        .cancel_goal(
            principal.tenant_id,
            principal.space_id,
            goal_id,
            principal.user_id,
        )
        .await?;
    if let Some(run_id) = goal.active_run_id {
        state.cancel.mark(run_id).await;
    }
    Ok(Json(goal))
}

/// `POST /goals/{id}/complete` — records the user's completion decision.
pub async fn complete_goal(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(goal_id): Path<Uuid>,
) -> Result<Json<GoalView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let goal = state
        .backend
        .complete_goal(
            principal.tenant_id,
            principal.space_id,
            goal_id,
            principal.user_id,
        )
        .await?;
    if let Some(run_id) = goal.active_run_id {
        state.cancel.mark(run_id).await;
    }
    Ok(Json(goal))
}

/// `POST /sessions/{id}/runs` — queues a run and stores its user message.
///
/// Before the run is created the daily run quota
/// (`LANTING_QUOTA_MAX_RUNS_PER_DAY`) is checked: a space that already used its
/// budget today gets `429 quota_exceeded`. `0` (the default) disables the
/// check.
pub async fn create_run(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateRunRequest>,
) -> Result<(StatusCode, Json<RunView>), ApiError> {
    authorize(&state, principal, Action::CreateRun)?;

    if body.input.kind != "text" {
        return Err(ApiError::bad_request(
            "unsupported_input",
            format!("unsupported input type {:?}", body.input.kind),
        ));
    }
    let parts = build_run_parts(&state, principal, &body.input.text, body.attachments).await?;

    enforce_quota(&state, principal).await?;

    let mut budget = parse_run_budget(
        body.reasoning_effort.as_deref(),
        body.mode.as_deref(),
        body.permission_mode.as_deref(),
        body.max_steps,
        body.workspace_root,
        &body.mcp_accounts,
        &body.knowledge_collection_ids,
    )?;
    if let Some(goal_id) = body.goal_id {
        if body.mode.as_deref() != Some("goal") {
            return Err(ApiError::bad_request(
                "goal_id_requires_goal_mode",
                "goal_id can only be supplied when mode is goal",
            ));
        }
        let value = budget.get_or_insert_with(|| serde_json::json!({}));
        let Some(object) = value.as_object_mut() else {
            return Err(ApiError::bad_request(
                "invalid_run_options",
                "run options must be a JSON object",
            ));
        };
        object.insert("goal_id".to_owned(), serde_json::json!(goal_id));
    }
    let selected_model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
    let run = state
        .backend
        .create_run(
            principal.tenant_id,
            principal.space_id,
            session_id,
            &parts,
            RunOptions {
                model: selected_model,
                agent_id: body.agent_id,
                budget,
                actor_user_id: Some(principal.user_id),
            },
        )
        .await?;

    Ok((StatusCode::CREATED, Json(run)))
}

/// `POST /sessions/{id}/branches` — forks before a message and starts a run.
pub async fn create_branch(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(session_id): Path<SessionId>,
    Json(body): Json<CreateBranchRequest>,
) -> Result<(StatusCode, Json<SessionBranchView>), ApiError> {
    authorize(&state, principal, Action::CreateRun)?;
    if body.input.kind != "text" {
        return Err(ApiError::bad_request(
            "unsupported_input",
            format!("unsupported input type {:?}", body.input.kind),
        ));
    }
    let parts = build_run_parts(&state, principal, &body.input.text, body.attachments).await?;
    enforce_quota(&state, principal).await?;
    let budget = parse_run_budget(
        body.reasoning_effort.as_deref(),
        body.mode.as_deref(),
        body.permission_mode.as_deref(),
        body.max_steps,
        body.workspace_root,
        &body.mcp_accounts,
        &body.knowledge_collection_ids,
    )?;
    let selected_model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
    let branch = state
        .backend
        .create_branch(
            principal.tenant_id,
            principal.space_id,
            session_id,
            body.before_message_id,
            &parts,
            RunOptions {
                model: selected_model,
                agent_id: body.agent_id,
                budget,
                actor_user_id: Some(principal.user_id),
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(branch)))
}

fn parse_run_budget(
    reasoning_effort: Option<&str>,
    mode: Option<&str>,
    permission_mode: Option<&str>,
    max_steps: Option<u32>,
    workspace_root: Option<String>,
    mcp_accounts: &[McpAccountSelection],
    knowledge_collection_ids: &[CollectionId],
) -> Result<Option<serde_json::Value>, ApiError> {
    let mut budget = serde_json::Map::new();
    if let Some(raw) = reasoning_effort
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let effort = lanting_provider::ReasoningEffort::parse(raw).ok_or_else(|| {
            ApiError::bad_request(
                "invalid_reasoning_effort",
                "reasoning_effort must be one of minimal, low, medium, high",
            )
        })?;
        budget.insert(
            "reasoning_effort".to_owned(),
            serde_json::json!(effort.as_str()),
        );
    }
    if let Some(raw) = permission_mode
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let permission_mode = raw.to_ascii_lowercase();
        if !matches!(
            permission_mode.as_str(),
            "request" | "approve_for_me" | "full_access"
        ) {
            return Err(ApiError::bad_request(
                "invalid_permission_mode",
                "permission_mode must be request, approve_for_me or full_access",
            ));
        }
        budget.insert(
            "permission_mode".to_owned(),
            serde_json::json!(permission_mode),
        );
    }
    if let Some(raw) = mode.map(str::trim).filter(|value| !value.is_empty()) {
        let mode = raw.to_ascii_lowercase();
        if !matches!(
            mode.as_str(),
            "chat" | "search" | "study" | "code" | "shopping" | "plan" | "goal"
        ) {
            return Err(ApiError::bad_request(
                "invalid_run_mode",
                "mode must be chat, search, study, code, shopping, plan or goal",
            ));
        }
        if mode != "chat" {
            budget.insert("mode".to_owned(), serde_json::json!(mode));
        }
    }
    if let Some(steps) = max_steps {
        if steps > 1000 {
            return Err(ApiError::bad_request(
                "invalid_max_steps",
                "max_steps must be between 0 and 1000 (0 removes the limit)",
            ));
        }
        budget.insert("max_steps".to_owned(), serde_json::json!(steps));
    }
    if let Some(root) = workspace_root.map(|value| value.trim().to_owned())
        && !root.is_empty()
    {
        if root.chars().count() > 2048 || root.contains('\0') {
            return Err(ApiError::bad_request(
                "invalid_workspace_root",
                "workspace_root must be at most 2048 characters and contain no NUL",
            ));
        }
        budget.insert("workspace_root".to_owned(), serde_json::json!(root));
    }
    if mcp_accounts.len() > 20 {
        return Err(ApiError::bad_request(
            "too_many_mcp_accounts",
            "at most 20 MCP account overrides may be selected for one run",
        ));
    }
    if !mcp_accounts.is_empty() {
        let mut selected = serde_json::Map::new();
        for selection in mcp_accounts {
            let key = selection.server_id.to_string();
            if selected.contains_key(&key) {
                return Err(ApiError::bad_request(
                    "duplicate_mcp_server",
                    "each MCP server may select only one account per run",
                ));
            }
            selected.insert(key, serde_json::json!(selection.connection_id));
        }
        budget.insert(
            "mcp_accounts".to_owned(),
            serde_json::Value::Object(selected),
        );
    }
    let mut selected_collections = Vec::new();
    for collection_id in knowledge_collection_ids {
        if !selected_collections.contains(collection_id) {
            selected_collections.push(*collection_id);
        }
    }
    if selected_collections.len() > 20 {
        return Err(ApiError::bad_request(
            "too_many_knowledge_collections",
            "at most 20 knowledge collections may be selected for one run",
        ));
    }
    if !selected_collections.is_empty() {
        budget.insert(
            "knowledge_collection_ids".to_owned(),
            serde_json::json!(selected_collections),
        );
    }
    Ok((!budget.is_empty()).then_some(serde_json::Value::Object(budget)))
}

pub(crate) async fn resolve_run_model(
    state: &AppState,
    principal: Principal,
    requested: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let Some(raw) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let catalogue = available_model_views(state, principal, true, true).await?;
    let selected = catalogue.iter().find(|model| {
        model.id == raw
            || model.selector.as_deref() == Some(raw)
            || format!("{}:{}", model.provider, model.id) == raw
    });
    let Some(selected) = selected else {
        let all = available_model_views(state, principal, true, false).await?;
        let exists = all.iter().any(|model| {
            model.id == raw
                || model.selector.as_deref() == Some(raw)
                || format!("{}:{}", model.provider, model.id) == raw
        });
        if exists {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "model_not_allowed",
                format!("model {raw} is not allowed in this space"),
            ));
        }
        return Err(ApiError::bad_request(
            "unknown_model",
            format!("unknown model {raw}"),
        ));
    };
    Ok(Some(
        selected
            .selector
            .clone()
            .unwrap_or_else(|| selected.id.clone()),
    ))
}

/// Refuses the run when the space already used its daily quota.
async fn enforce_quota(state: &AppState, principal: Principal) -> Result<(), ApiError> {
    let settings = state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?;
    let quota = settings
        .run_quota_per_day
        .map(|limit| Quota::new(u64::try_from(limit).unwrap_or_default()))
        .unwrap_or(state.quota);
    let (from, to) = Quota::day_window(Utc::now());
    if !quota.is_unlimited() {
        let runs_today = state
            .backend
            .count_runs_between(principal.tenant_id, principal.space_id, from, to)
            .await?;
        if quota.exceeded(runs_today) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "quota_exceeded",
                format!(
                    "daily run quota of {} runs reached",
                    quota.max_runs_per_day()
                ),
            ));
        }
    }
    if let Some(limit) = settings.member_run_quota_per_day {
        let member_quota = Quota::new(u64::try_from(limit).unwrap_or_default());
        if !member_quota.is_unlimited() {
            let runs_today = state
                .backend
                .count_user_runs_between(
                    principal.tenant_id,
                    principal.space_id,
                    principal.user_id,
                    from,
                    to,
                )
                .await?;
            if member_quota.exceeded(runs_today) {
                return Err(ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "member_quota_exceeded",
                    format!(
                        "daily member run quota of {} runs reached",
                        member_quota.max_runs_per_day()
                    ),
                ));
            }
        }
    }

    Ok(())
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
    authorize(&state, principal, Action::CancelRun)?;

    // 404 when the run does not exist in this tenant.
    let run = state.backend.get_run(principal.tenant_id, run_id).await?;
    state.cancel.mark(run_id).await;
    if let Ok(descendants) = state
        .backend
        .cancel_descendants(principal.tenant_id, run_id)
        .await
    {
        for descendant in descendants {
            state.cancel.mark(descendant).await;
        }
    }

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

/// `GET /runs/{id}/tree` — root and descendants for the team visualization.
pub async fn run_tree(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(run_id): Path<RunId>,
) -> Result<Json<Vec<RunTreeNodeView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        state.backend.run_tree(principal.tenant_id, run_id).await?,
    ))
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
    authorize(&state, principal, Action::ReadSession)?;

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

/// `GET /runs/{id}/approvals` — approvals requested by one run.
pub async fn list_run_approvals(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(run_id): Path<RunId>,
) -> Result<Json<Vec<ApprovalView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    state.backend.get_run(principal.tenant_id, run_id).await?;
    Ok(Json(
        state
            .backend
            .list_approvals(principal.tenant_id, run_id)
            .await?,
    ))
}

/// Request body of `POST /approvals/{id}`.
#[derive(Debug, Deserialize)]
pub struct ApprovalDecisionRequest {
    /// `approved` or `denied`.
    pub decision: String,
}

/// `POST /approvals/{id}` — approve or deny a pending tool call.
pub async fn decide_approval(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(approval_id): Path<ApprovalId>,
    Json(body): Json<ApprovalDecisionRequest>,
) -> Result<Json<ApprovalView>, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let status = match body.decision.trim() {
        "approved" => ApprovalStatus::Approved,
        "denied" => ApprovalStatus::Denied,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_decision",
                "decision must be approved or denied",
            ));
        }
    };
    Ok(Json(
        state
            .backend
            .decide_approval(principal.tenant_id, approval_id, status, principal.user_id)
            .await?,
    ))
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

/// `GET /projects` — the projects of the caller's space.
pub async fn list_projects(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ProjectView>>, ApiError> {
    authorize(&state, principal, Action::ReadProject)?;

    let projects = state
        .backend
        .list_projects(principal.tenant_id, principal.space_id)
        .await?;

    Ok(Json(projects))
}

/// Request body of `POST /projects`.
#[derive(Debug, Deserialize)]
pub struct CreateProjectRequest {
    /// Human readable name.
    pub name: String,
    /// System instructions applied to sessions of the project.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Default model for runs started in the project.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Optional shared repository URL.
    #[serde(default)]
    pub repository_url: Option<String>,
    /// `space` (default) or `private`.
    #[serde(default)]
    pub visibility: Option<String>,
}

fn normalize_project_visibility(raw: Option<String>) -> Result<String, ApiError> {
    match raw
        .as_deref()
        .unwrap_or("space")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "space" => Ok("space".to_owned()),
        "private" => Ok("private".to_owned()),
        _ => Err(ApiError::bad_request(
            "invalid_project_visibility",
            "project visibility must be space or private",
        )),
    }
}

fn normalize_repository_url(raw: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = raw.map(|value| value.trim().to_owned()) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 2048 || value.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_repository_url",
            "repository_url must be at most 2048 characters and contain no NUL",
        ));
    }
    let valid_url = url::Url::parse(&value).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https" | "ssh")
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.host_str().is_some()
    });
    let valid_scp = value
        .strip_prefix("git@")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(host, path)| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
                && !path.trim_matches('/').is_empty()
        });
    if !valid_url && !valid_scp {
        return Err(ApiError::bad_request(
            "invalid_repository_url",
            "repository_url must be an http(s), ssh or git@host:path URL without embedded credentials",
        ));
    }
    Ok(Some(value))
}

/// `POST /projects` — creates a project in the caller's space.
pub async fn create_project(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateProjectRequest>,
) -> Result<(StatusCode, Json<ProjectView>), ApiError> {
    authorize(&state, principal, Action::WriteProject)?;

    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("empty_name", "project name is empty"));
    }
    let visibility = normalize_project_visibility(body.visibility)?;

    let project = state
        .backend
        .create_project(
            principal.tenant_id,
            principal.space_id,
            NewProjectInput {
                name: name.to_owned(),
                instructions: body.instructions.unwrap_or_default(),
                default_model: normalize_optional(body.default_model),
                repository_url: normalize_repository_url(body.repository_url)?,
                visibility,
            },
        )
        .await?;

    Ok((StatusCode::CREATED, Json(project)))
}

/// Request body of `PATCH /projects/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateProjectRequest {
    /// New name.
    #[serde(default)]
    pub name: Option<String>,
    /// New instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// New default model; `null` clears it, omitting the field leaves it alone.
    #[serde(default, deserialize_with = "double_option")]
    pub default_model: Option<Option<String>>,
    /// New repository URL; `null` clears it, omitting leaves it alone.
    #[serde(default, deserialize_with = "double_option")]
    pub repository_url: Option<Option<String>>,
    /// New visibility.
    #[serde(default)]
    pub visibility: Option<String>,
}

/// `PATCH /projects/{id}` — applies a partial update to a project.
pub async fn update_project(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(project_id): Path<ProjectId>,
    Json(body): Json<UpdateProjectRequest>,
) -> Result<Json<ProjectView>, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;

    let name = match body.name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(ApiError::bad_request("empty_name", "project name is empty"));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let visibility = body
        .visibility
        .map(|value| normalize_project_visibility(Some(value)))
        .transpose()?;

    let project = state
        .backend
        .update_project(
            principal.tenant_id,
            project_id,
            ProjectPatch {
                name,
                instructions: body.instructions,
                default_model: body.default_model.map(normalize_optional),
                repository_url: body
                    .repository_url
                    .map(normalize_repository_url)
                    .transpose()?,
                visibility,
            },
        )
        .await?;

    Ok(Json(project))
}

/// `DELETE /projects/{id}` — deletes a project; its sessions are detached.
pub async fn delete_project(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(project_id): Path<ProjectId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;

    state
        .backend
        .delete_project(principal.tenant_id, principal.space_id, project_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// `GET /projects/{id}/members` — project owner and collaborators.
pub async fn list_project_members(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(project_id): Path<ProjectId>,
) -> Result<Json<Vec<ProjectMemberView>>, ApiError> {
    authorize(&state, principal, Action::ReadProject)?;
    Ok(Json(
        state
            .backend
            .list_project_members(principal.tenant_id, principal.space_id, project_id)
            .await?,
    ))
}

/// Request body of `PUT /projects/{id}/members/{user_id}`.
#[derive(Debug, Deserialize)]
pub struct SetProjectMemberRequest {
    /// `editor` or `viewer`.
    pub role: String,
}

/// `PUT /projects/{id}/members/{user_id}` — adds or updates a collaborator.
pub async fn set_project_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((project_id, user_id)): Path<(ProjectId, lanting_types::UserId)>,
    Json(body): Json<SetProjectMemberRequest>,
) -> Result<Json<ProjectMemberView>, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let role = body.role.trim().to_ascii_lowercase();
    if !matches!(role.as_str(), "editor" | "viewer") {
        return Err(ApiError::bad_request(
            "invalid_project_member_role",
            "project collaborator role must be editor or viewer",
        ));
    }
    let member = state
        .backend
        .set_project_member(
            principal.tenant_id,
            principal.space_id,
            project_id,
            user_id,
            &role,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "project.member.set",
        )
        .await;
    Ok(Json(member))
}

/// `DELETE /projects/{id}/members/{user_id}` — removes a collaborator.
pub async fn remove_project_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((project_id, user_id)): Path<(ProjectId, lanting_types::UserId)>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    state
        .backend
        .remove_project_member(principal.tenant_id, principal.space_id, project_id, user_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "project.member.remove",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /projects/{id}/shares`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateProjectShareRequest {
    /// Optional lifetime in hours.
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

/// `POST /projects/{id}/shares` — creates a revocable Project template link.
pub async fn create_project_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(project_id): Path<ProjectId>,
    Json(body): Json<CreateProjectShareRequest>,
) -> Result<(StatusCode, Json<CreatedProjectShareView>), ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let expires_at = share_expiry(body.expires_in_hours)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let share = state
        .backend
        .create_project_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            project_id,
            &hash_share_token(&token),
            expires_at,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "project.share.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(CreatedProjectShareView {
            share,
            path: format!("/project-shares/{token}"),
            token,
        }),
    ))
}

/// `GET /projects/{id}/shares` — share metadata for one Project.
pub async fn list_project_shares(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(project_id): Path<ProjectId>,
) -> Result<Json<Vec<ProjectShareView>>, ApiError> {
    authorize(&state, principal, Action::ReadProject)?;
    Ok(Json(
        state
            .backend
            .list_project_shares(principal.tenant_id, principal.space_id, project_id)
            .await?,
    ))
}

/// `DELETE /project-shares/{id}` — revokes a Project share link.
pub async fn revoke_project_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(share_id): Path<Uuid>,
) -> Result<Json<ProjectShareView>, ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    let share = state
        .backend
        .revoke_project_share(principal.tenant_id, principal.space_id, share_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "project.share.revoke",
        )
        .await;
    Ok(Json(share))
}

async fn resolve_public_project_share(
    state: &AppState,
    token: &str,
) -> Result<PublicProjectShareView, ApiError> {
    if !valid_share_token(token) {
        return Err(ApiError::not_found("Project share not found"));
    }
    state
        .backend
        .public_project_share(&hash_share_token(token))
        .await?
        .ok_or_else(|| ApiError::not_found("Project share not found"))
}

/// `GET /project-shares/{token}` — public HTML profile for a Project share.
pub async fn public_project_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_project_share(&state, &token).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_project_share(&profile, &token)),
    )
        .into_response())
}

/// `GET /project-shares/{token}/json` — public, privacy-filtered snapshot.
pub async fn public_project_share_json(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_project_share(&state, &token).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(profile)).into_response())
}

/// `POST /project-shares/{token}/import` — copies a Project template into the
/// authenticated caller's active space.
pub async fn import_project_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(token): Path<String>,
) -> Result<(StatusCode, Json<ProjectView>), ApiError> {
    authorize(&state, principal, Action::WriteProject)?;
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Project share not found"));
    }
    let project = state
        .backend
        .import_project_share(
            principal.tenant_id,
            principal.space_id,
            &hash_share_token(&token),
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "project.share.import",
        )
        .await;
    Ok((StatusCode::CREATED, Json(project)))
}

fn render_public_project_share(profile: &PublicProjectShareView, token: &str) -> String {
    let instructions = if profile.instructions.trim().is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Instructions</h2><pre>{}</pre></section>",
            escape_html(&profile.instructions)
        )
    };
    let sessions = if profile.session_titles.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Chats</h2><ul>{}</ul></section>",
            profile
                .session_titles
                .iter()
                .map(|title| format!("<li>{}</li>", escape_html(title)))
                .collect::<Vec<_>>()
                .join("")
        )
    };
    let files = if profile.file_names.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Files</h2><ul>{}</ul></section>",
            profile
                .file_names
                .iter()
                .map(|name| format!("<li>{}</li>", escape_html(name)))
                .collect::<Vec<_>>()
                .join("")
        )
    };
    let model = profile
        .default_model
        .as_deref()
        .map(|model| {
            format!(
                "<p><strong>Default model:</strong> {}</p>",
                escape_html(model)
            )
        })
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{name} · Lanting Project</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:760px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:32px;margin:8px 0 12px}}\
         .eyebrow{{color:#6b7280;font-size:13px;text-transform:uppercase;letter-spacing:.04em}}\
         section{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         h2{{font-size:14px;margin:0 0 10px}}p{{margin:8px 0}}ul{{margin:0;padding-left:20px}}\
         pre{{white-space:pre-wrap;overflow-wrap:anywhere;background:#111827;color:#f9fafb;padding:14px;border-radius:8px}}\
         footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main>\
         <p class=\"eyebrow\">Lanting Project</p><h1>{name}</h1>{model}{instructions}{sessions}{files}\
         <section><h2>Import template</h2><p>Open Lanting, choose Import, and paste this page URL.</p>\
         <pre>{token}</pre></section><footer>Shared from Lanting. Project instructions, chat titles and file names are included; message bodies, file contents and member details remain private.</footer>\
         </main></body></html>",
        name = escape_html(&profile.name),
        model = model,
        instructions = instructions,
        sessions = sessions,
        files = files,
        token = escape_html(token),
    )
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

/// `GET /models` — the model catalogue the clients offer in a model picker.
///
/// Built-in models are merged with team and personal model configurations.
#[derive(Debug, Default, Deserialize)]
pub struct ModelQuery {
    /// Return every available model, including models outside the space allowlist.
    #[serde(default)]
    pub all: Option<bool>,
}

pub async fn list_models(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ModelQuery>,
) -> Result<Json<Vec<ModelView>>, ApiError> {
    // Listing models is a read; every role that may read a session may read
    // the catalogue it picks a model from.
    authorize(&state, principal, Action::ReadSession)?;
    let models =
        available_model_views(&state, principal, true, !query.all.unwrap_or(false)).await?;
    Ok(Json(models))
}

/// One model provider the gateway can invoke.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderView {
    /// Canonical provider identifier stored with credentials and configs.
    pub id: &'static str,
    /// Human-readable provider name.
    pub name: &'static str,
}

fn provider_display_name(provider: &str) -> &'static str {
    match provider {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "gemini" => "Gemini",
        "openai-compat" => "OpenAI-compatible",
        _ => "Unknown provider",
    }
}

/// `GET /providers` — providers supported by the platform credential store.
pub async fn list_providers(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ProviderView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    Ok(Json(
        lanting_provider::SUPPORTED_PROVIDERS
            .into_iter()
            .map(|id| ProviderView {
                id,
                name: provider_display_name(id),
            })
            .collect(),
    ))
}

async fn allowed_models_for_space(
    state: &AppState,
    principal: Principal,
) -> Result<Vec<String>, ApiError> {
    if let Some(store) = state.store.as_ref() {
        let mut tx = store.begin_tenant(principal.tenant_id).await?;
        let settings = space_config::effective_space_settings(&mut tx, principal.space_id).await?;
        tx.commit().await?;
        return Ok(settings.allowed_models);
    }
    Ok(state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?
        .allowed_models)
}

async fn available_model_views(
    state: &AppState,
    principal: Principal,
    include_personal: bool,
    apply_allowlist: bool,
) -> Result<Vec<ModelView>, ApiError> {
    let allowed = if apply_allowlist {
        allowed_models_for_space(state, principal).await?
    } else {
        Vec::new()
    };
    let matches_allowed = |model: &ModelView| {
        allowed.is_empty()
            || allowed.iter().any(|entry| {
                entry == &model.id
                    || entry == &format!("{}:{}", model.provider, model.id)
                    || model.selector.as_deref() == Some(entry.as_str())
            })
    };
    let credentials = state
        .backend
        .list_credentials(principal.tenant_id, principal.space_id)
        .await?;
    let mut models = Vec::new();
    for model in lanting_provider::known_models() {
        for credential in credentials
            .iter()
            .filter(|credential| credential.provider == model.provider)
        {
            let selector = format!("credential:{}:{}", credential.id, model.id);
            let view = ModelView {
                id: model.id.clone(),
                provider: model.provider.clone(),
                display_name: model.display_name.clone(),
                capabilities: model.capabilities,
                selector: Some(selector),
                source: Some("team".to_owned()),
                config_id: None,
                config_name: Some(credential.label.clone()),
                credential_id: Some(credential.id),
            };
            if !apply_allowlist || matches_allowed(&view) {
                models.push(view);
            }
        }
    }
    let configs = state
        .backend
        .list_model_configs(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    for config in configs {
        if config.scope == "personal" && !include_personal {
            continue;
        }
        for model in config.models {
            if !model.roles.contains(&lanting_provider::ModelRole::Chat) {
                continue;
            }
            let selector =
                lanting_provider::model_config_selector(&config.id.to_string(), &model.id);
            let view = ModelView {
                id: model.id,
                provider: config.provider.clone(),
                display_name: model.display_name,
                capabilities: model.capabilities,
                selector: Some(selector),
                source: Some(config.scope.clone()),
                config_id: Some(config.id),
                config_name: Some(config.name.clone()),
                credential_id: None,
            };
            if !apply_allowlist || matches_allowed(&view) {
                models.push(view);
            }
        }
    }
    if let Some(store) = state.store.as_ref() {
        for service in store
            .list_model_services(principal.tenant_id, principal.space_id, principal.user_id)
            .await
            .map_err(ApiError::from)?
        {
            if service.scope == "personal" && !include_personal {
                continue;
            }
            let configured =
                serde_json::from_value::<Vec<ModelConfigModel>>(service.models).unwrap_or_default();
            for model in configured {
                if !model.roles.contains(&lanting_provider::ModelRole::Chat) {
                    continue;
                }
                let selector =
                    lanting_provider::model_config_selector(&service.id.to_string(), &model.id);
                let view = ModelView {
                    id: model.id,
                    provider: service.provider.clone(),
                    display_name: model.display_name,
                    capabilities: model.capabilities,
                    selector: Some(selector),
                    source: Some(service.scope.clone()),
                    config_id: Some(service.id),
                    config_name: Some(service.name.clone()),
                    credential_id: None,
                };
                if !apply_allowlist || matches_allowed(&view) {
                    models.push(view);
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    models.retain(|model| {
        seen.insert((
            model.selector.clone(),
            model.provider.clone(),
            model.id.clone(),
        ))
    });
    Ok(models)
}

/// Query of `GET /model-configs`.
#[derive(Debug, Default, Deserialize)]
pub struct ModelConfigQuery {
    /// Optional `team` or `personal` filter.
    pub scope: Option<String>,
}

/// Request body of `POST /model-configs` and `PATCH /model-configs/{id}`.
#[derive(Debug, Deserialize)]
pub struct ModelConfigRequest {
    /// `team` or `personal`; ignored on update.
    #[serde(default)]
    pub scope: Option<String>,
    /// Human readable configuration name.
    pub name: String,
    /// Provider adapter name; defaults to `openai-compat`.
    #[serde(default)]
    pub provider: Option<String>,
    /// Upstream API base URL.
    pub base_url: String,
    /// API token; optional on update to keep the stored token.
    #[serde(default)]
    pub token: Option<String>,
    /// Model metadata entries.
    #[serde(default)]
    pub models: Vec<ModelConfigModel>,
}

/// `GET /model-configs` — team and personal configurations visible to the caller.
pub async fn list_model_configs(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<ModelConfigQuery>,
) -> Result<Json<Vec<ModelConfigView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let mut configs = state
        .backend
        .list_model_configs(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    if let Some(scope) = query
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        configs.retain(|config| config.scope == scope);
    }
    Ok(Json(configs))
}

/// `POST /model-configs` — creates a team or personal model configuration.
pub async fn create_model_config(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ModelConfigRequest>,
) -> Result<(StatusCode, Json<ModelConfigView>), ApiError> {
    let scope = normalize_model_config_scope(body.scope.as_deref())?;
    if scope == "team" {
        authorize(&state, principal, Action::WriteCredential)?;
    } else {
        authorize(&state, principal, Action::CreateRun)?;
    }
    if !state.backend.byok_enabled() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "model_config_disabled",
            "model configuration storage is disabled: LANTING_MASTER_KEY is not configured",
        ));
    }
    let token = body
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("invalid_model_config", "token is required"))?;
    let input = NewModelConfigInput {
        scope,
        name: normalize_model_config_name(&body.name)?,
        provider: normalize_model_config_provider(body.provider.as_deref())?,
        base_url: normalize_model_config_base_url(&body.base_url)?,
        token: token.to_owned(),
        models: normalize_model_config_models(body.models)?,
    };
    let config = state
        .backend
        .create_model_config(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            input,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(config)))
}

/// `PATCH /model-configs/{id}` — updates a configuration owned by the caller.
pub async fn update_model_config(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(config_id): Path<Uuid>,
    Json(body): Json<ModelConfigRequest>,
) -> Result<Json<ModelConfigView>, ApiError> {
    let existing = state
        .backend
        .list_model_configs(principal.tenant_id, principal.space_id, principal.user_id)
        .await?
        .into_iter()
        .find(|config| config.id == config_id)
        .ok_or_else(|| ApiError::not_found("model configuration not found"))?;
    if existing.scope == "team" {
        authorize(&state, principal, Action::WriteCredential)?;
    } else {
        authorize(&state, principal, Action::CreateRun)?;
    }
    let input = ModelConfigPatchInput {
        name: normalize_model_config_name(&body.name)?,
        provider: normalize_model_config_provider(body.provider.as_deref())?,
        base_url: normalize_model_config_base_url(&body.base_url)?,
        token: body
            .token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        models: normalize_model_config_models(body.models)?,
    };
    let config = state
        .backend
        .update_model_config(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            config_id,
            input,
        )
        .await?;
    Ok(Json(config))
}

/// `DELETE /model-configs/{id}` — revokes a configuration owned by the caller.
pub async fn delete_model_config(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(config_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let existing = state
        .backend
        .list_model_configs(principal.tenant_id, principal.space_id, principal.user_id)
        .await?
        .into_iter()
        .find(|config| config.id == config_id)
        .ok_or_else(|| ApiError::not_found("model configuration not found"))?;
    if existing.scope == "team" {
        authorize(&state, principal, Action::WriteCredential)?;
    } else {
        authorize(&state, principal, Action::CreateRun)?;
    }
    ensure_model_resource_not_default(
        &state,
        principal,
        config_id,
        lanting_provider::ModelReferenceKind::Config,
    )
    .await?;
    state
        .backend
        .delete_model_config(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            config_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /model-configs/fetch-models`.
#[derive(Debug, Deserialize)]
pub struct FetchModelsRequest {
    /// Upstream API base URL.
    pub base_url: String,
    /// Optional token; when omitted and `config_id` is present the stored token is used.
    #[serde(default)]
    pub token: Option<String>,
    /// Existing configuration id used to resolve a stored token.
    #[serde(default)]
    pub config_id: Option<Uuid>,
}

/// `POST /model-configs/fetch-models` — discovers models from an OpenAI-compatible endpoint.
pub async fn fetch_model_config_models(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<FetchModelsRequest>,
) -> Result<Json<Vec<ModelConfigModel>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let base_url = normalize_model_config_base_url(&body.base_url)?;
    let token = match body
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
    {
        Some(token) => Some(token),
        None => match body.config_id {
            Some(config_id) => {
                state
                    .backend
                    .model_config_token(
                        principal.tenant_id,
                        principal.space_id,
                        principal.user_id,
                        config_id,
                    )
                    .await?
            }
            None => None,
        },
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|err| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "model_fetch_failed",
                format!("could not build HTTP client: {err}"),
            )
        })?;
    let mut request = client.get(format!("{base_url}/models"));
    if let Some(token) = token.as_deref() {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_fetch_failed",
            format!("could not reach model endpoint: {err}"),
        )
    })?;
    let status = response.status();
    let bytes = response.bytes().await.map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_fetch_failed",
            format!("could not read model endpoint response: {err}"),
        )
    })?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_fetch_failed",
            "model endpoint response is too large",
        ));
    }
    if !status.is_success() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_fetch_failed",
            format!("model endpoint returned HTTP {}", status.as_u16()),
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_fetch_failed",
            format!("model endpoint returned invalid JSON: {err}"),
        )
    })?;
    let items = value
        .get("data")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut models = Vec::new();
    for item in items {
        let (id, display_name) = match &item {
            serde_json::Value::String(id) => (id.trim().to_owned(), id.trim().to_owned()),
            serde_json::Value::Object(object) => {
                let id = object
                    .get("id")
                    .or_else(|| object.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let display_name = object
                    .get("name")
                    .or_else(|| object.get("display_name"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(&id)
                    .to_owned();
                (id, display_name)
            }
            _ => continue,
        };
        if id.is_empty() || id.chars().count() > 256 || !seen.insert(id.clone()) {
            continue;
        }
        let mut capabilities = lanting_provider::capabilities_for("openai-compat", &id);
        capabilities.max_context_tokens = capabilities.max_context_tokens.max(8_192);
        models.push(ModelConfigModel {
            id,
            display_name,
            capabilities,
            roles: vec![lanting_provider::ModelRole::Chat],
            embedding_dimension: None,
        });
        if models.len() >= 200 {
            break;
        }
    }
    Ok(Json(models))
}

fn normalize_model_config_scope(raw: Option<&str>) -> Result<String, ApiError> {
    let scope = raw.unwrap_or("personal").trim().to_ascii_lowercase();
    match scope.as_str() {
        "team" | "personal" => Ok(scope),
        _ => Err(ApiError::bad_request(
            "invalid_model_config",
            "scope must be team or personal",
        )),
    }
}

fn normalize_model_config_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad_request(
            "invalid_model_config",
            "name must be between 1 and 100 characters",
        ));
    }
    Ok(name.to_owned())
}

fn normalize_model_config_provider(raw: Option<&str>) -> Result<String, ApiError> {
    let provider = raw.unwrap_or("openai-compat").trim().to_ascii_lowercase();
    let provider = match provider.as_str() {
        "" | "openai-compat" | "openai_compat" | "openai-compatible" | "compat" => "openai-compat",
        "openai" => "openai",
        "anthropic" | "claude" => "anthropic",
        "gemini" | "google" => "gemini",
        _ => {
            return Err(ApiError::bad_request(
                "invalid_model_config",
                "provider must be openai, anthropic, gemini or openai-compat",
            ));
        }
    };
    Ok(provider.to_owned())
}

fn normalize_model_config_base_url(raw: &str) -> Result<String, ApiError> {
    let base_url = raw.trim().trim_end_matches('/');
    if base_url.is_empty()
        || base_url.chars().count() > 2048
        || !(base_url.starts_with("http://") || base_url.starts_with("https://"))
    {
        return Err(ApiError::bad_request(
            "invalid_model_config",
            "base_url must be an http:// or https:// URL",
        ));
    }
    Ok(base_url.to_owned())
}

fn normalize_model_config_models(
    models: Vec<ModelConfigModel>,
) -> Result<Vec<ModelConfigModel>, ApiError> {
    if models.len() > 200 {
        return Err(ApiError::bad_request(
            "invalid_model_config",
            "at most 200 models may be configured",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut normalized = Vec::with_capacity(models.len());
    for mut model in models {
        model.id = model.id.trim().to_owned();
        model.display_name = model.display_name.trim().to_owned();
        if model.id.is_empty()
            || model.id.chars().count() > 256
            || model.display_name.is_empty()
            || model.display_name.chars().count() > 200
        {
            return Err(ApiError::bad_request(
                "invalid_model_config",
                "each model needs an id (max 256) and display_name (max 200)",
            ));
        }
        if !seen.insert(model.id.clone()) {
            return Err(ApiError::bad_request(
                "invalid_model_config",
                format!("duplicate model id {}", model.id),
            ));
        }
        if model.roles.is_empty() {
            return Err(ApiError::bad_request(
                "invalid_model_config",
                "each model must enable at least one usage role",
            ));
        }
        model.roles.sort_by_key(|role| role.as_str());
        model.roles.dedup();
        if model
            .roles
            .contains(&lanting_provider::ModelRole::Embedding)
        {
            match model.embedding_dimension {
                Some(value) if value == lanting_knowledge::SCHEMA_EMBEDDING_DIM as u32 => {}
                _ => {
                    return Err(ApiError::bad_request(
                        "invalid_model_config",
                        "embedding models must declare dimension 1536",
                    ));
                }
            }
        } else {
            model.embedding_dimension = None;
        }
        if model.capabilities.max_context_tokens == 0 {
            model.capabilities.max_context_tokens =
                lanting_provider::ModelCapabilities::conservative().max_context_tokens;
        }
        if model.capabilities.max_output_tokens == 0 {
            model.capabilities.max_output_tokens =
                lanting_provider::ModelCapabilities::conservative().max_output_tokens;
        }
        if model.capabilities.max_output_tokens > model.capabilities.max_context_tokens {
            model.capabilities.max_output_tokens = model.capabilities.max_context_tokens;
        }
        normalized.push(model);
    }
    Ok(normalized)
}

// ---------------------------------------------------------------------------
// Usage
// ---------------------------------------------------------------------------

/// Query parameters of `GET /usage`.
#[derive(Debug, Default, Deserialize)]
pub struct UsageQuery {
    /// Start of the window (RFC 3339); defaults to the start of the UTC day of
    /// `to`.
    #[serde(default)]
    pub from: Option<String>,
    /// End of the window (RFC 3339); defaults to now.
    #[serde(default)]
    pub to: Option<String>,
}

/// `GET /usage?from=&to=` — the token usage of the caller's space.
pub async fn usage_summary(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<UsageQuery>,
) -> Result<Json<UsageView>, ApiError> {
    authorize(&state, principal, Action::ReadUsage)?;

    let to = match query.to.as_deref() {
        Some(raw) => parse_timestamp("to", raw)?,
        None => Utc::now(),
    };
    let from = match query.from.as_deref() {
        Some(raw) => parse_timestamp("from", raw)?,
        None => Quota::day_window(to).0,
    };
    if from >= to {
        return Err(ApiError::bad_request(
            "invalid_range",
            "`from` must be before `to`",
        ));
    }

    let usage = state
        .backend
        .usage_summary(principal.tenant_id, principal.space_id, from, to)
        .await?;

    Ok(Json(usage))
}

/// `GET /usage/breakdown?from=&to=` — usage split by model, day and member.
pub async fn usage_breakdown(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<UsageQuery>,
) -> Result<Json<UsageBreakdownView>, ApiError> {
    authorize(&state, principal, Action::ReadUsage)?;
    let to = match query.to.as_deref() {
        Some(raw) => parse_timestamp("to", raw)?,
        None => Utc::now(),
    };
    let from = match query.from.as_deref() {
        Some(raw) => parse_timestamp("from", raw)?,
        None => to - Duration::days(30),
    };
    if from >= to {
        return Err(ApiError::bad_request(
            "invalid_range",
            "`from` must be before `to`",
        ));
    }
    Ok(Json(
        state
            .backend
            .usage_breakdown(principal.tenant_id, principal.space_id, from, to)
            .await?,
    ))
}

fn parse_timestamp(field: &str, raw: &str) -> Result<DateTime<Utc>, ApiError> {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|parsed| parsed.with_timezone(&Utc))
        .map_err(|_| {
            ApiError::bad_request(
                "invalid_timestamp",
                format!("`{field}` must be an RFC 3339 timestamp"),
            )
        })
}

// ---------------------------------------------------------------------------
// Credentials (BYOK)
// ---------------------------------------------------------------------------

/// Request body of `POST /credentials`.
#[derive(Debug, Deserialize)]
pub struct CreateCredentialRequest {
    /// Provider the key is for, e.g. `openai`.
    pub provider: String,
    /// Upstream endpoint; provider defaults are used when omitted.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Human readable label chosen by the user.
    #[serde(default)]
    pub label: Option<String>,
    /// The API key; sealed before it reaches the database and never echoed.
    pub api_key: String,
}

/// `POST /credentials` — stores a BYOK API key sealed with the master key.
///
/// The response carries `{id, provider, label, created_at}` and never the key.
/// When `LANTING_MASTER_KEY` is not configured BYOK is disabled and the request
/// answers `503 byok_disabled` instead of storing a plaintext key.
pub async fn create_credential(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateCredentialRequest>,
) -> Result<(StatusCode, Json<CredentialView>), ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;

    if !state.backend.byok_enabled() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "byok_disabled",
            "BYOK credentials are disabled: LANTING_MASTER_KEY is not configured",
        ));
    }

    let raw_provider = body.provider.trim();
    if raw_provider.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_credential",
            "provider is empty",
        ));
    }
    let provider = lanting_provider::canonical_provider_name(raw_provider);
    if !lanting_provider::SUPPORTED_PROVIDERS.contains(&provider.as_str()) {
        return Err(ApiError::bad_request(
            "unsupported_provider",
            format!(
                "unsupported provider {raw_provider}; use {}",
                lanting_provider::SUPPORTED_PROVIDERS.join(", ")
            ),
        ));
    }
    let api_key = body.api_key.trim();
    if api_key.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_credential",
            "api_key is empty",
        ));
    }

    let label = body.label.unwrap_or_default();
    let base_url = normalize_credential_base_url(&provider, body.base_url.as_deref())?;
    let credential = state
        .backend
        .create_credential(
            principal.tenant_id,
            principal.space_id,
            &provider,
            &base_url,
            label.trim(),
            api_key,
        )
        .await?;

    Ok((StatusCode::CREATED, Json(credential)))
}

/// Request body of `PATCH /credentials/{id}`.
#[derive(Debug, Deserialize)]
pub struct UpdateCredentialRequest {
    /// Replacement upstream endpoint.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Replacement label; omitted keeps the current value.
    #[serde(default)]
    pub label: Option<String>,
    /// Replacement token; omitted keeps the encrypted value.
    #[serde(default)]
    pub api_key: Option<String>,
}

/// `PATCH /credentials/{id}` — edits endpoint metadata and optionally rotates a token.
pub async fn update_credential(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(credential_id): Path<Uuid>,
    Json(body): Json<UpdateCredentialRequest>,
) -> Result<Json<CredentialView>, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let existing = state
        .backend
        .list_credentials(principal.tenant_id, principal.space_id)
        .await?
        .into_iter()
        .find(|credential| credential.id == credential_id)
        .ok_or_else(|| ApiError::not_found("credential not found"))?;
    let base_url = normalize_credential_base_url(
        &existing.provider,
        body.base_url.as_deref().or(Some(&existing.base_url)),
    )?;
    let label = body.label.unwrap_or(existing.label);
    let api_key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let credential = state
        .backend
        .update_credential(
            principal.tenant_id,
            credential_id,
            &base_url,
            label.trim(),
            api_key,
        )
        .await?;
    Ok(Json(credential))
}

fn normalize_credential_base_url(provider: &str, raw: Option<&str>) -> Result<String, ApiError> {
    if let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) {
        return normalize_model_config_base_url(raw);
    }
    let default = match provider {
        "openai" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com",
        "gemini" => "https://generativelanguage.googleapis.com",
        _ => "",
    };
    if default.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_credential",
            "base_url is required for this provider",
        ));
    }
    Ok(default.to_owned())
}

/// `GET /credentials` — lists the live credentials of the caller's space,
/// redacted.
pub async fn list_credentials(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<CredentialView>>, ApiError> {
    authorize(&state, principal, Action::ReadCredential)?;

    let credentials = state
        .backend
        .list_credentials(principal.tenant_id, principal.space_id)
        .await?;

    Ok(Json(credentials))
}

/// `DELETE /credentials/{id}` — revokes a credential.
pub async fn delete_credential(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(credential_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    ensure_model_resource_not_default(
        &state,
        principal,
        credential_id,
        lanting_provider::ModelReferenceKind::Credential,
    )
    .await?;

    state
        .backend
        .revoke_credential(principal.tenant_id, principal.space_id, credential_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

async fn ensure_model_resource_not_default(
    state: &AppState,
    principal: Principal,
    resource_id: Uuid,
    kind: lanting_provider::ModelReferenceKind,
) -> Result<(), ApiError> {
    let settings = state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?;
    for selector in [
        settings.default_model.as_deref(),
        settings.embedding_model.as_deref(),
        settings.speech_model.as_deref(),
        settings.transcription_model.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(reference) = lanting_provider::parse_model_reference(selector)
            && reference.kind() == kind
            && reference.id() == resource_id
        {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "model_in_use",
                "replace this workspace model default before deleting the configuration",
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Knowledge: collections, documents, search
// ---------------------------------------------------------------------------

/// `GET /collections` — the collections of the caller's space, newest first.
#[derive(Debug, Deserialize)]
pub struct CollectionQuery {
    /// Restrict the list to collections of one project.
    pub project_id: Option<ProjectId>,
}

pub async fn list_collections(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<CollectionQuery>,
) -> Result<Json<Vec<CollectionView>>, ApiError> {
    authorize(&state, principal, Action::ReadKnowledge)?;

    let collections = state
        .backend
        .list_collections(principal.tenant_id, principal.space_id, query.project_id)
        .await?;

    Ok(Json(collections))
}

/// Body of `POST /collections`.
#[derive(Debug, Deserialize)]
pub struct CreateCollectionRequest {
    /// Name of the new collection, unique inside the space.
    pub name: String,
    /// Project the collection belongs to, when it holds project files.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
}

/// `POST /collections` — creates a collection.
pub async fn create_collection(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateCollectionRequest>,
) -> Result<(StatusCode, Json<CollectionView>), ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;

    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "empty_name",
            "collection name must not be empty",
        ));
    }

    let collection = state
        .backend
        .create_collection(
            principal.tenant_id,
            principal.space_id,
            body.project_id,
            name,
        )
        .await?;

    Ok((StatusCode::CREATED, Json(collection)))
}

/// `PATCH /collections/{id}` — renames a collection.
pub async fn rename_collection(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(collection_id): Path<CollectionId>,
    Json(body): Json<CreateCollectionRequest>,
) -> Result<Json<CollectionView>, ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "empty_name",
            "collection name must not be empty",
        ));
    }
    Ok(Json(
        state
            .backend
            .rename_collection(principal.tenant_id, principal.space_id, collection_id, name)
            .await?,
    ))
}

/// `DELETE /collections/{id}` — deletes a collection; its documents stay.
pub async fn delete_collection(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(collection_id): Path<CollectionId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;

    state
        .backend
        .delete_collection(principal.tenant_id, principal.space_id, collection_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Query string of `GET /documents`.
#[derive(Debug, Default, Deserialize)]
pub struct DocumentQuery {
    /// Narrows the listing to one collection.
    #[serde(default)]
    pub collection_id: Option<CollectionId>,
    /// Narrows the listing to documents of one project's collections.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
}

/// `GET /documents` — the documents of the caller's space, newest first.
pub async fn list_documents(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<DocumentQuery>,
) -> Result<Json<Vec<DocumentView>>, ApiError> {
    authorize(&state, principal, Action::ReadKnowledge)?;

    let documents = state
        .backend
        .list_documents(
            principal.tenant_id,
            principal.space_id,
            query.collection_id,
            query.project_id,
        )
        .await?;

    Ok(Json(documents))
}

/// Body of `POST /documents`.
#[derive(Debug, Deserialize)]
pub struct CreateDocumentRequest {
    /// Collection the document is filed into, when it is filed.
    #[serde(default)]
    pub collection_id: Option<CollectionId>,
    /// Human readable name.
    pub name: String,
    /// MIME type of `content`; only plain text flavours are accepted in M2.
    pub mime: String,
    /// Extracted plain text of the document.
    #[serde(default)]
    pub content: String,
    /// Object key returned by `POST /documents/uploads`.
    #[serde(default)]
    pub object_key: Option<String>,
    /// Declared object size for a direct upload.
    #[serde(default)]
    pub byte_size: Option<i64>,
}

/// The MIME types `POST /documents` accepts in M2.
///
/// Binary formats (PDF, DOCX, ...) need an extraction step that M2 does not
/// have yet; the client is expected to send already extracted text.
pub const SUPPORTED_MIMES: [&str; 3] = ["text/plain", "text/markdown", "text/html"];
/// MIME types accepted by direct S3 uploads.
pub const UPLOAD_MIMES: [&str; 7] = [
    "text/plain",
    "text/markdown",
    "text/html",
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
];

/// Request body of `POST /documents/uploads`.
#[derive(Debug, Deserialize)]
pub struct CreateDocumentUploadRequest {
    /// Human readable document name.
    pub name: String,
    /// MIME type of the file to upload.
    pub mime: String,
    /// Declared byte size.
    #[serde(default)]
    pub byte_size: Option<i64>,
}

/// Presigned direct-upload response.
#[derive(Debug, serde::Serialize)]
pub struct DocumentUploadView {
    /// Object key to pass to `POST /documents`.
    pub object_key: String,
    /// Presigned PUT URL.
    pub upload_url: String,
    /// URL lifetime in seconds.
    pub expires_in: u64,
}

/// `POST /documents/uploads` — creates a presigned S3 PUT URL.
pub async fn create_document_upload(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateDocumentUploadRequest>,
) -> Result<(StatusCode, Json<DocumentUploadView>), ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "empty_name",
            "document name must not be empty",
        ));
    }
    let mime = normalize_mime(&body.mime);
    if !UPLOAD_MIMES.contains(&mime.as_str()) {
        return Err(ApiError::bad_request(
            "unsupported_mime",
            format!("mime type must be one of {}", UPLOAD_MIMES.join(", ")),
        ));
    }
    let Some(store) = &state.object_store else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "s3_disabled",
            "LANTING_S3_ENDPOINT, LANTING_S3_ACCESS_KEY and LANTING_S3_SECRET_KEY are required",
        ));
    };
    let object_key = format!(
        "{}/{}/{}",
        principal.tenant_id,
        principal.space_id,
        Uuid::new_v4()
    );
    let upload_url = store
        .presign_put(&object_key, DEFAULT_PRESIGN_TTL)
        .map_err(|err| ApiError::internal(err.to_string()))?;
    Ok((
        StatusCode::CREATED,
        Json(DocumentUploadView {
            object_key,
            upload_url,
            expires_in: DEFAULT_PRESIGN_TTL.as_secs(),
        }),
    ))
}

/// Largest `content` `POST /documents` accepts, in bytes (1 MiB).
///
/// axum's default request body limit (2 MiB, implicit) bounds the whole JSON
/// envelope, which leaves room for a single document of almost 2 MiB of text —
/// that is hundreds of chunks and as many embedding calls in the worker, for
/// an upload no M2 client ever sends. Capping the text itself at 1 MiB keeps
/// one ingestion bounded while staying far above a realistic plain-text
/// document (hundreds of pages). Anything larger is refused up front with
/// `400 content_too_large` instead of failing mid-pipeline.
pub const MAX_CONTENT_BYTES: usize = 1024 * 1024;

/// Longest `q` `GET /knowledge/search` accepts, in characters (512).
///
/// The query is both embedded (dense ranking) and parsed by Postgres full text
/// (lexical ranking); a natural-language question is a handful of words, and
/// stuffing kilobytes into the embedding input does not improve recall. 512
/// characters is well above any real query and keeps the URL and the
/// embedding call bounded; longer queries answer `400 query_too_long`.
pub const MAX_QUERY_CHARS: usize = 512;

/// `POST /documents` — stores an uploaded document in `pending` state.
///
/// The document is not searchable until the worker has chunked and embedded
/// it; `GET /documents` reports the ingestion state. `content` longer than
/// [`MAX_CONTENT_BYTES`] is refused with `400 content_too_large`.
pub async fn create_document(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateDocumentRequest>,
) -> Result<(StatusCode, Json<DocumentView>), ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;

    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "empty_name",
            "document name must not be empty",
        ));
    }

    let mime = normalize_mime(&body.mime);
    let supported = if body.object_key.is_some() {
        &UPLOAD_MIMES[..]
    } else {
        &SUPPORTED_MIMES[..]
    };
    if !supported.contains(&mime.as_str()) {
        return Err(ApiError::bad_request(
            "unsupported_mime",
            format!("mime type must be one of {}", supported.join(", ")),
        ));
    }

    if body.object_key.is_none() && body.content.trim().is_empty() {
        return Err(ApiError::bad_request(
            "empty_content",
            "document content must not be empty",
        ));
    }

    if body.object_key.is_none() && body.content.len() > MAX_CONTENT_BYTES {
        return Err(ApiError::bad_request(
            "content_too_large",
            format!("document content must be at most {MAX_CONTENT_BYTES} bytes"),
        ));
    }

    if let Some(object_key) = &body.object_key {
        let prefix = format!("{}/{}/", principal.tenant_id, principal.space_id);
        if !object_key.starts_with(&prefix) {
            return Err(ApiError::bad_request(
                "invalid_object_key",
                "object_key does not belong to the caller's tenant/space",
            ));
        }
    }

    let document = state
        .backend
        .create_document(
            principal.tenant_id,
            principal.space_id,
            NewDocumentInput {
                collection_id: body.collection_id,
                name: name.to_owned(),
                mime,
                content: body.content,
                object_key: body.object_key,
                byte_size: body.byte_size,
            },
        )
        .await?;

    Ok((StatusCode::CREATED, Json(document)))
}

/// `DELETE /documents/{id}` — deletes a document together with its chunks.
pub async fn delete_document(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(document_id): Path<DocumentId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteKnowledge)?;

    state
        .backend
        .delete_document(principal.tenant_id, principal.space_id, document_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Query of `POST /files`.
#[derive(Debug, Deserialize)]
pub struct UploadUserFileQuery {
    /// Original file name.
    pub name: String,
    /// MIME type.
    pub mime: String,
}

/// Query of `GET /files`.
#[derive(Debug, Default, Deserialize)]
pub struct UserFileListQuery {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

/// `POST /files?name=&mime=` — uploads raw bytes into the caller's personal
/// file library through object storage.
pub async fn upload_user_file(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<UploadUserFileQuery>,
    bytes: Bytes,
) -> Result<(StatusCode, Json<UserFileView>), ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let name = query.name.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::bad_request(
            "invalid_file_name",
            "file name must be 1..=200 characters",
        ));
    }
    let mime = normalize_mime(&query.mime);
    let (kind, max_bytes) = user_file_kind_and_limit(&mime).ok_or_else(|| {
        ApiError::bad_request(
            "unsupported_file_type",
            format!("unsupported library file MIME type {mime:?}"),
        )
    })?;
    if bytes.is_empty() {
        return Err(ApiError::bad_request(
            "empty_file",
            "library file must not be empty",
        ));
    }
    if bytes.len() > max_bytes {
        return Err(ApiError::bad_request(
            "file_too_large",
            format!("library file exceeds {max_bytes} bytes"),
        ));
    }
    let Some(store) = &state.object_store else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "s3_disabled",
            "LANTING_S3_ENDPOINT, LANTING_S3_ACCESS_KEY and LANTING_S3_SECRET_KEY are required",
        ));
    };
    let object_key = format!(
        "{}/{}/library/{}/{}",
        principal.tenant_id,
        principal.space_id,
        principal.user_id,
        Uuid::new_v4()
    );
    store.put(&object_key, &mime, &bytes).await.map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "object_store_error",
            err.to_string(),
        )
    })?;
    let file = match state
        .backend
        .create_user_file(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewUserFileInput {
                name: name.to_owned(),
                mime,
                kind: kind.to_owned(),
                byte_size: i64::try_from(bytes.len()).unwrap_or(i64::MAX),
                object_key: object_key.clone(),
            },
        )
        .await
    {
        Ok(file) => file,
        Err(error) => {
            let _ = store.delete(&object_key).await;
            return Err(error.into());
        }
    };
    Ok((StatusCode::CREATED, Json(file)))
}

/// `GET /files` — lists the caller's personal file library.
pub async fn list_user_files(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<UserFileListQuery>,
) -> Result<Json<Vec<UserFileView>>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let kind = query
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if kind.is_some_and(|value| !matches!(value, "text" | "image" | "document" | "audio" | "video"))
    {
        return Err(ApiError::bad_request(
            "invalid_file_kind",
            "file kind must be text, image, document, audio or video",
        ));
    }
    let limit = query.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::bad_request(
            "invalid_file_limit",
            "file limit must be between 1 and 200",
        ));
    }
    let offset = query.offset.unwrap_or(0);
    if offset < 0 {
        return Err(ApiError::bad_request(
            "invalid_file_offset",
            "file offset must not be negative",
        ));
    }
    let files = state
        .backend
        .list_user_files(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            kind,
            limit,
            offset,
        )
        .await?;
    Ok(Json(files))
}

/// `GET /files/{id}` — loads one personal file library item.
pub async fn get_user_file(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(file_id): Path<UserFileId>,
) -> Result<Json<UserFileView>, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let file = state
        .backend
        .get_user_file(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            file_id,
        )
        .await?;
    Ok(Json(file))
}

/// `GET /files/{id}/content` — authenticated gateway proxy for one library
/// object, avoiding direct object-store URLs in clients.
pub async fn get_user_file_content(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(file_id): Path<UserFileId>,
) -> Result<Response, ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let file = state
        .backend
        .get_user_file(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            file_id,
        )
        .await?;
    let Some(store) = &state.object_store else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "s3_disabled",
            "object storage is not configured",
        ));
    };
    let bytes = store.get(&file.object_key).await.map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "object_store_error",
            err.to_string(),
        )
    })?;
    let content_type = HeaderValue::from_str(&file.mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    Ok((
        [
            (CONTENT_TYPE, content_type),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=300"),
            ),
        ],
        bytes,
    )
        .into_response())
}

/// `DELETE /files/{id}` — removes one personal library item and its object.
pub async fn delete_user_file(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(file_id): Path<UserFileId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteSession)?;
    let file = state
        .backend
        .delete_user_file(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            file_id,
        )
        .await?;
    if let Some(store) = &state.object_store {
        let _ = store.delete(&file.object_key).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /files/{id}/exports`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateFileExportRequest {
    /// Ticket lifetime in seconds, 30..=600.
    #[serde(default)]
    pub expires_in_seconds: Option<u32>,
}

/// `POST /files/{id}/exports` — mints a short-lived personal file download
/// ticket after confirming the caller owns the file.
pub async fn create_file_export(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(file_id): Path<UserFileId>,
    Json(body): Json<CreateFileExportRequest>,
) -> Result<(StatusCode, Json<FileExportView>), ApiError> {
    authorize(&state, principal, Action::ReadSession)?;
    let expires_at = artifact_export_expiry(body.expires_in_seconds)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = hash_share_token(&token);
    let file = state
        .backend
        .create_file_export(
            principal.tenant_id,
            principal.space_id,
            FileExportInput {
                user_id: principal.user_id,
                file_id,
                token_hash: &token_hash,
                expires_at,
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "file.export.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(FileExportView {
            file_id,
            filename: file.name,
            mime: file.mime,
            path: format!("/file-exports/{token}"),
            expires_at,
        }),
    ))
}

/// `GET /file-exports/{token}` — downloads one personal file using a
/// short-lived bearer ticket.
pub async fn public_file_export(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("File export not found"));
    }
    let download = state
        .backend
        .public_file_export(&hash_share_token(&token))
        .await?
        .ok_or_else(|| ApiError::not_found("File export not found"))?;
    let Some(store) = &state.object_store else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "s3_disabled",
            "object storage is not configured",
        ));
    };
    let bytes = store.get(&download.file.object_key).await.map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "object_store_error",
            err.to_string(),
        )
    })?;
    let disposition = format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_export_filename(&download.file.name),
        rfc5987_encode(&download.file.name)
    );
    Ok((
        [
            (CONTENT_TYPE, download.file.mime),
            (CONTENT_DISPOSITION, disposition),
            (CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

/// Query string of `GET /knowledge/search`.
#[derive(Debug, Default, Deserialize)]
pub struct KnowledgeSearchQuery {
    /// The user's query.
    #[serde(default)]
    pub q: String,
    /// Narrows the search to one collection.
    #[serde(default)]
    pub collection_id: Option<CollectionId>,
    /// Narrows the search to one project's files.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// How many hits to return; defaults to [`DEFAULT_TOP_K`], capped at
    /// [`MAX_TOP_K`].
    #[serde(default)]
    pub top_k: Option<i64>,
}

/// `GET /knowledge/search` — hybrid (dense + lexical, RRF fused) search.
///
/// `q` longer than [`MAX_QUERY_CHARS`] (after trimming) is refused with
/// `400 query_too_long`.
pub async fn search_knowledge(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<KnowledgeSearchQuery>,
) -> Result<Json<Vec<SearchHitView>>, ApiError> {
    authorize(&state, principal, Action::ReadKnowledge)?;

    let q = query.q.trim();
    if q.is_empty() {
        return Err(ApiError::bad_request(
            "empty_query",
            "search query must not be empty",
        ));
    }

    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(ApiError::bad_request(
            "query_too_long",
            format!("search query must be at most {MAX_QUERY_CHARS} characters"),
        ));
    }

    let top_k = query.top_k.unwrap_or(DEFAULT_TOP_K).clamp(1, MAX_TOP_K);

    let hits = state
        .backend
        .search_knowledge(
            principal.tenant_id,
            principal.space_id,
            KnowledgeSearchRequest {
                query: q.to_owned(),
                collection_id: query.collection_id,
                project_id: query.project_id,
                top_k,
            },
        )
        .await?;

    Ok(Json(hits))
}

/// `GET /chunks/{id}` — opens the source citation of a search hit.
pub async fn get_citation(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(chunk_id): Path<lanting_store::ChunkId>,
) -> Result<Json<CitationView>, ApiError> {
    authorize(&state, principal, Action::ReadKnowledge)?;
    Ok(Json(
        state
            .backend
            .get_citation(principal.tenant_id, chunk_id)
            .await?,
    ))
}

/// `GET /memories` — long-term memories of the caller's space.
pub async fn list_memories(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<MemoryView>>, ApiError> {
    authorize(&state, principal, Action::ReadMemory)?;
    Ok(Json(
        state
            .backend
            .list_memories(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `POST /memories`.
#[derive(Debug, Deserialize)]
pub struct CreateMemoryRequest {
    /// Scope (`user`, `space`, or `project`).
    pub scope: lanting_store::MemoryScope,
    /// Memory text.
    pub content: String,
    /// Pinned flag.
    #[serde(default)]
    pub pinned: bool,
    /// Project scope.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
}

/// `POST /memories`.
pub async fn create_memory(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateMemoryRequest>,
) -> Result<(StatusCode, Json<MemoryView>), ApiError> {
    authorize(&state, principal, Action::WriteMemory)?;
    let content = body.content.trim();
    if content.is_empty() {
        return Err(ApiError::bad_request(
            "empty_content",
            "memory content is empty",
        ));
    }
    if body.scope == lanting_store::MemoryScope::Project && body.project_id.is_none() {
        return Err(ApiError::bad_request(
            "missing_project",
            "project-scoped memory requires project_id",
        ));
    }
    let memory = state
        .backend
        .create_memory(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewMemoryInput {
                scope: body.scope,
                content: content.to_owned(),
                pinned: body.pinned,
                project_id: body.project_id,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(memory)))
}

/// Request body of `PATCH /memories/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateMemoryRequest {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

/// `PATCH /memories/{id}`.
pub async fn update_memory(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(memory_id): Path<lanting_store::MemoryId>,
    Json(body): Json<UpdateMemoryRequest>,
) -> Result<Json<MemoryView>, ApiError> {
    authorize(&state, principal, Action::WriteMemory)?;
    let content = body.content.map(|value| value.trim().to_owned());
    if content.as_deref() == Some("") {
        return Err(ApiError::bad_request(
            "empty_content",
            "memory content is empty",
        ));
    }
    Ok(Json(
        state
            .backend
            .update_memory(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                memory_id,
                MemoryPatch {
                    content,
                    pinned: body.pinned,
                },
            )
            .await?,
    ))
}

/// `DELETE /memories/{id}`.
pub async fn delete_memory(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(memory_id): Path<lanting_store::MemoryId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteMemory)?;
    state
        .backend
        .delete_memory(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            memory_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /agents` — reusable agents of the caller's space.
pub async fn list_agents(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<AgentView>>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    Ok(Json(
        state
            .backend
            .list_agents(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `POST /agent-builder/draft`.
#[derive(Debug, Deserialize)]
pub struct AgentDraftRequest {
    /// Natural-language description of the desired assistant.
    pub description: String,
    /// Optional model selector used to generate the draft.
    #[serde(default)]
    pub model: Option<String>,
}

/// `POST /agent-builder/draft` — turn a description into an editable Agent draft.
pub async fn draft_agent(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<AgentDraftRequest>,
) -> Result<Json<AgentDraftView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let description = crate::agent_builder::normalize_agent_description(&body.description)?;
    let model = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    Ok(Json(
        state
            .backend
            .draft_agent(principal.tenant_id, principal.space_id, &description, model)
            .await?,
    ))
}

/// Request body of `POST /agents`.
#[derive(Debug, Deserialize)]
pub struct CreateAgentRequest {
    #[serde(default)]
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub system_prompt: String,
    pub model: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp_server_ids: Vec<lanting_store::McpServerId>,
    #[serde(default)]
    pub budget: Option<serde_json::Value>,
    #[serde(default)]
    pub conversation_starters: Vec<String>,
    #[serde(default)]
    pub knowledge_collection_ids: Vec<CollectionId>,
    #[serde(default)]
    pub actions: Vec<AgentActionInput>,
    #[serde(default = "default_agent_visibility")]
    pub visibility: String,
}

const MAX_AGENT_ROLE_CHARS: usize = 120;
const MAX_AGENT_DESCRIPTION_CHARS: usize = 2000;
const MAX_AGENT_MCP_SERVERS: usize = 20;
const MAX_AGENT_STARTERS: usize = 6;
const MAX_AGENT_STARTER_CHARS: usize = 200;
const MAX_AGENT_KNOWLEDGE_COLLECTIONS: usize = 20;
const MAX_AGENT_ACTIONS: usize = 20;
const MAX_AGENT_ACTION_PARAMETERS: usize = 30;
const MAX_AGENT_ACTION_DESCRIPTION_CHARS: usize = 1000;

fn default_agent_visibility() -> String {
    "team".to_owned()
}

fn normalize_agent_role(raw: String) -> Result<String, ApiError> {
    let role = raw.trim().to_owned();
    if role.chars().count() > MAX_AGENT_ROLE_CHARS {
        return Err(ApiError::bad_request(
            "invalid_agent_role",
            format!("agent role must be at most {MAX_AGENT_ROLE_CHARS} characters"),
        ));
    }
    Ok(role)
}

fn normalize_agent_visibility(raw: String) -> Result<String, ApiError> {
    let visibility = raw.trim().to_ascii_lowercase();
    if !matches!(visibility.as_str(), "private" | "team") {
        return Err(ApiError::bad_request(
            "invalid_agent_visibility",
            "agent visibility must be private or team",
        ));
    }
    Ok(visibility)
}

fn normalize_agent_mcp_servers(
    raw: Vec<lanting_store::McpServerId>,
) -> Result<Vec<lanting_store::McpServerId>, ApiError> {
    let mut servers = Vec::new();
    for server_id in raw {
        if !servers.contains(&server_id) {
            servers.push(server_id);
        }
    }
    if servers.len() > MAX_AGENT_MCP_SERVERS {
        return Err(ApiError::bad_request(
            "too_many_agent_mcp_servers",
            format!("an agent may bind at most {MAX_AGENT_MCP_SERVERS} MCP servers"),
        ));
    }
    Ok(servers)
}

fn normalize_agent_description(raw: String) -> Result<String, ApiError> {
    let description = raw.trim().to_owned();
    if description.chars().count() > MAX_AGENT_DESCRIPTION_CHARS {
        return Err(ApiError::bad_request(
            "invalid_agent_description",
            format!("agent description must be at most {MAX_AGENT_DESCRIPTION_CHARS} characters"),
        ));
    }
    Ok(description)
}

fn normalize_agent_starters(raw: Vec<String>) -> Result<Vec<String>, ApiError> {
    let mut starters = Vec::new();
    for value in raw {
        let starter = value.trim();
        if starter.is_empty() {
            continue;
        }
        if starter.chars().count() > MAX_AGENT_STARTER_CHARS {
            return Err(ApiError::bad_request(
                "invalid_agent_starter",
                format!(
                    "conversation starters must be at most {MAX_AGENT_STARTER_CHARS} characters"
                ),
            ));
        }
        if !starters.iter().any(|existing| existing == starter) {
            starters.push(starter.to_owned());
        }
    }
    if starters.len() > MAX_AGENT_STARTERS {
        return Err(ApiError::bad_request(
            "too_many_agent_starters",
            format!("an agent may have at most {MAX_AGENT_STARTERS} conversation starters"),
        ));
    }
    Ok(starters)
}

fn normalize_agent_collections(raw: Vec<CollectionId>) -> Result<Vec<CollectionId>, ApiError> {
    let mut collections = Vec::new();
    for collection_id in raw {
        if !collections.contains(&collection_id) {
            collections.push(collection_id);
        }
    }
    if collections.len() > MAX_AGENT_KNOWLEDGE_COLLECTIONS {
        return Err(ApiError::bad_request(
            "too_many_agent_collections",
            format!(
                "an agent may attach at most {MAX_AGENT_KNOWLEDGE_COLLECTIONS} knowledge collections"
            ),
        ));
    }
    Ok(collections)
}

fn normalize_agent_actions(raw: Vec<AgentActionInput>) -> Result<Vec<AgentActionInput>, ApiError> {
    if raw.len() > MAX_AGENT_ACTIONS {
        return Err(ApiError::bad_request(
            "too_many_agent_actions",
            format!("an agent may define at most {MAX_AGENT_ACTIONS} actions"),
        ));
    }
    let mut actions: Vec<AgentActionInput> = Vec::with_capacity(raw.len());
    for mut action in raw {
        action.name = action.name.trim().to_owned();
        if action.name.is_empty()
            || action.name.len() > 64
            || !action
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(ApiError::bad_request(
                "invalid_action_name",
                "action name must be 1-64 letters, digits, underscores or hyphens",
            ));
        }
        if actions.iter().any(|existing| existing.name == action.name) {
            return Err(ApiError::bad_request(
                "duplicate_action_name",
                format!("duplicate action name {}", action.name),
            ));
        }
        action.description = action.description.trim().to_owned();
        if action.description.chars().count() > MAX_AGENT_ACTION_DESCRIPTION_CHARS {
            return Err(ApiError::bad_request(
                "invalid_action_description",
                format!(
                    "action description must be at most {MAX_AGENT_ACTION_DESCRIPTION_CHARS} characters"
                ),
            ));
        }
        action.method = action.method.trim().to_ascii_uppercase();
        if !matches!(
            action.method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
        ) {
            return Err(ApiError::bad_request(
                "invalid_action_method",
                "action method must be GET, POST, PUT, PATCH, DELETE or HEAD",
            ));
        }
        action.url = action.url.trim().to_owned();
        validate_agent_action_url(&action.url)?;
        if action.parameters.len() > MAX_AGENT_ACTION_PARAMETERS {
            return Err(ApiError::bad_request(
                "too_many_action_parameters",
                format!("an action may have at most {MAX_AGENT_ACTION_PARAMETERS} parameters"),
            ));
        }
        let mut parameter_names = Vec::new();
        for parameter in &mut action.parameters {
            parameter.name = parameter.name.trim().to_owned();
            if parameter.name.is_empty()
                || !parameter
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            {
                return Err(ApiError::bad_request(
                    "invalid_action_parameter",
                    "action parameter names must contain only letters, digits, underscores or hyphens",
                ));
            }
            if parameter_names.iter().any(|name| name == &parameter.name) {
                return Err(ApiError::bad_request(
                    "duplicate_action_parameter",
                    format!("duplicate action parameter {}", parameter.name),
                ));
            }
            parameter_names.push(parameter.name.clone());
            parameter.location = parameter.location.trim().to_ascii_lowercase();
            if !matches!(parameter.location.as_str(), "path" | "query" | "header") {
                return Err(ApiError::bad_request(
                    "invalid_action_parameter_location",
                    "action parameter location must be path, query or header",
                ));
            }
            if parameter.location == "header" && !valid_header_name(&parameter.name) {
                return Err(ApiError::bad_request(
                    "invalid_action_header",
                    format!("{} is not a valid HTTP header name", parameter.name),
                ));
            }
            if parameter.location == "path" {
                parameter.required = true;
                if !action.url.contains(&format!("{{{}}}", parameter.name)) {
                    return Err(ApiError::bad_request(
                        "missing_action_path_parameter",
                        format!(
                            "URL does not contain path placeholder {{{}}}",
                            parameter.name
                        ),
                    ));
                }
            }
            if !parameter.schema.is_object() {
                return Err(ApiError::bad_request(
                    "invalid_action_schema",
                    "action parameter schema must be a JSON object",
                ));
            }
        }
        if action
            .request_body
            .as_ref()
            .is_some_and(|schema| !schema.is_object())
        {
            return Err(ApiError::bad_request(
                "invalid_action_schema",
                "action request body schema must be a JSON object",
            ));
        }
        if action
            .auth_secret
            .as_ref()
            .is_some_and(|secret| secret.len() > 4096)
        {
            return Err(ApiError::bad_request(
                "invalid_action_secret",
                "action secret must be at most 4096 bytes",
            ));
        }
        if action
            .oauth_client_secret
            .as_ref()
            .is_some_and(|secret| secret.len() > 4096)
        {
            return Err(ApiError::bad_request(
                "invalid_action_oauth_client_secret",
                "OAuth client secret must be at most 4096 bytes",
            ));
        }
        match action.auth_type {
            AgentActionAuthType::None | AgentActionAuthType::Bearer => {
                action.auth_name = None;
                action.auth_location = None;
                action.oauth_authorization_url = None;
                action.oauth_token_url = None;
                action.oauth_client_id = None;
                action.oauth_client_secret = None;
                action.oauth_scopes.clear();
                action.oauth_token_exchange_method = None;
                action.clear_oauth_client_secret = true;
            }
            AgentActionAuthType::ApiKey => {
                let name = action
                    .auth_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request(
                            "missing_action_auth_name",
                            "API-key actions require auth_name",
                        )
                    })?
                    .to_owned();
                let location = action
                    .auth_location
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("header")
                    .to_ascii_lowercase();
                if !matches!(location.as_str(), "header" | "query") {
                    return Err(ApiError::bad_request(
                        "invalid_action_auth_location",
                        "API-key auth_location must be header or query",
                    ));
                }
                if location == "header" && !valid_header_name(&name) {
                    return Err(ApiError::bad_request(
                        "invalid_action_auth_name",
                        "API-key auth_name is not a valid HTTP header name",
                    ));
                }
                action.auth_name = Some(name);
                action.auth_location = Some(location);
                action.oauth_authorization_url = None;
                action.oauth_token_url = None;
                action.oauth_client_id = None;
                action.oauth_client_secret = None;
                action.oauth_scopes.clear();
                action.oauth_token_exchange_method = None;
                action.clear_oauth_client_secret = true;
            }
            AgentActionAuthType::OAuth => {
                action.auth_name = None;
                action.auth_location = None;
                action.auth_secret = None;
                action.clear_auth_secret = true;
                let authorization_url = action
                    .oauth_authorization_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request(
                            "missing_action_oauth_authorization_url",
                            "OAuth actions require oauth_authorization_url",
                        )
                    })?
                    .to_owned();
                validate_agent_action_url(&authorization_url)?;
                let token_url = action
                    .oauth_token_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request(
                            "missing_action_oauth_token_url",
                            "OAuth actions require oauth_token_url",
                        )
                    })?
                    .to_owned();
                validate_agent_action_url(&token_url)?;
                let client_id = action
                    .oauth_client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request(
                            "missing_action_oauth_client_id",
                            "OAuth actions require oauth_client_id",
                        )
                    })?
                    .to_owned();
                if client_id.len() > 512 || client_id.bytes().any(|byte| byte.is_ascii_control()) {
                    return Err(ApiError::bad_request(
                        "invalid_action_oauth_client_id",
                        "OAuth client id must be at most 512 bytes without control characters",
                    ));
                }
                let mut scopes = Vec::new();
                for raw in std::mem::take(&mut action.oauth_scopes) {
                    for scope in raw.split_whitespace() {
                        if scope.len() > 256
                            || !scope.bytes().all(|byte| {
                                byte.is_ascii_graphic() && byte != b'"' && byte != b'\\'
                            })
                        {
                            return Err(ApiError::bad_request(
                                "invalid_action_oauth_scope",
                                "OAuth scopes must be printable ASCII tokens of at most 256 bytes",
                            ));
                        }
                        if !scopes.iter().any(|existing| existing == scope) {
                            scopes.push(scope.to_owned());
                        }
                    }
                }
                if scopes.len() > 64 {
                    return Err(ApiError::bad_request(
                        "too_many_action_oauth_scopes",
                        "OAuth actions may request at most 64 scopes",
                    ));
                }
                let method = action
                    .oauth_token_exchange_method
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("default")
                    .to_ascii_lowercase();
                let method = match method.as_str() {
                    "default" | "client_secret_post" => "default",
                    "basic" | "client_secret_basic" => "basic",
                    _ => {
                        return Err(ApiError::bad_request(
                            "invalid_action_oauth_token_exchange_method",
                            "oauth_token_exchange_method must be default or basic",
                        ));
                    }
                };
                action.oauth_authorization_url = Some(authorization_url);
                action.oauth_token_url = Some(token_url);
                action.oauth_client_id = Some(client_id);
                action.oauth_scopes = scopes;
                action.oauth_token_exchange_method = Some(method.to_owned());
            }
        }
        if action.clear_auth_secret {
            action.auth_secret = None;
        }
        if action.clear_oauth_client_secret {
            action.oauth_client_secret = None;
        }
        actions.push(action);
    }
    Ok(actions)
}

fn valid_header_name(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn validate_agent_action_url(raw: &str) -> Result<(), ApiError> {
    let parsed = reqwest::Url::parse(raw).map_err(|_| {
        ApiError::bad_request("invalid_action_url", "action URL is not a valid URL")
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ApiError::bad_request(
            "invalid_action_url",
            "action URL must be http(s) without embedded credentials",
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ApiError::bad_request("invalid_action_url", "action URL has no host"))?;
    if host.eq_ignore_ascii_case("localhost") {
        return Err(ApiError::bad_request(
            "invalid_action_url",
            "action URL must not target localhost",
        ));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let blocked = match ip {
            std::net::IpAddr::V4(ip) => {
                ip.is_loopback()
                    || ip.is_private()
                    || ip.is_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
            }
            std::net::IpAddr::V6(ip) => {
                ip.is_loopback()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local()
                    || ip.is_unspecified()
                    || ip.is_multicast()
            }
        };
        if blocked {
            return Err(ApiError::bad_request(
                "invalid_action_url",
                "action URL must not target a private or loopback address",
            ));
        }
    }
    Ok(())
}

/// `POST /agents`.
pub async fn create_agent(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateAgentRequest>,
) -> Result<(StatusCode, Json<AgentView>), ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let role = normalize_agent_role(body.role)?;
    let visibility = normalize_agent_visibility(body.visibility)?;
    let name = body.name.trim();
    let model = body.model.trim();
    if name.is_empty() || model.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_agent",
            "agent name and model are required",
        ));
    }
    let description = normalize_agent_description(body.description)?;
    let conversation_starters = normalize_agent_starters(body.conversation_starters)?;
    let knowledge_collection_ids = normalize_agent_collections(body.knowledge_collection_ids)?;
    let mcp_server_ids = normalize_agent_mcp_servers(body.mcp_server_ids)?;
    let actions = normalize_agent_actions(body.actions)?;
    let agent = state
        .backend
        .create_agent(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewAgentInput {
                role,
                name: name.to_owned(),
                description,
                system_prompt: body.system_prompt,
                model: model.to_owned(),
                tools: body.tools,
                skills: body.skills,
                mcp_server_ids,
                budget: body.budget,
                conversation_starters,
                knowledge_collection_ids,
                actions,
                visibility,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

/// Request body of `PATCH /agents/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateAgentRequest {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub mcp_server_ids: Option<Vec<lanting_store::McpServerId>>,
    #[serde(default)]
    pub budget: Option<serde_json::Value>,
    #[serde(default)]
    pub conversation_starters: Option<Vec<String>>,
    #[serde(default)]
    pub knowledge_collection_ids: Option<Vec<CollectionId>>,
    #[serde(default)]
    pub actions: Option<Vec<AgentActionInput>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub visibility: Option<String>,
}

/// `PATCH /agents/{id}` — applies a partial update to an agent.
pub async fn update_agent(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<lanting_store::AgentId>,
    Json(body): Json<UpdateAgentRequest>,
) -> Result<Json<AgentView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let role = body.role.map(normalize_agent_role).transpose()?;
    let visibility = body
        .visibility
        .map(normalize_agent_visibility)
        .transpose()?;
    let name = body.name.map(|value| value.trim().to_owned());
    let model = body.model.map(|value| value.trim().to_owned());
    if name.as_deref().is_some_and(str::is_empty) || model.as_deref().is_some_and(str::is_empty) {
        return Err(ApiError::bad_request(
            "invalid_agent",
            "agent name and model must not be empty",
        ));
    }
    let description = body
        .description
        .map(normalize_agent_description)
        .transpose()?;
    let conversation_starters = body
        .conversation_starters
        .map(normalize_agent_starters)
        .transpose()?;
    let knowledge_collection_ids = body
        .knowledge_collection_ids
        .map(normalize_agent_collections)
        .transpose()?;
    let mcp_server_ids = body
        .mcp_server_ids
        .map(normalize_agent_mcp_servers)
        .transpose()?;
    let actions = body.actions.map(normalize_agent_actions).transpose()?;
    Ok(Json(
        state
            .backend
            .update_agent(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                agent_id,
                AgentPatch {
                    role,
                    name,
                    description,
                    system_prompt: body.system_prompt,
                    model,
                    tools: body.tools,
                    skills: body.skills,
                    mcp_server_ids,
                    budget: body.budget,
                    conversation_starters,
                    knowledge_collection_ids,
                    actions,
                    enabled: body.enabled,
                    visibility,
                },
            )
            .await?,
    ))
}

/// Request body of `POST /agent-actions/openapi`.
#[derive(Debug, Deserialize)]
pub struct ImportAgentActionsRequest {
    /// OpenAPI 3 document as a JSON object or JSON/YAML-encoded string.
    pub openapi: serde_json::Value,
    /// Optional base URL overriding `servers[0].url`.
    #[serde(default)]
    pub base_url: Option<String>,
}

/// `POST /agent-actions/openapi` — converts OpenAPI 3 operations into Agent
/// Action definitions for the builder preview.
pub async fn import_agent_actions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ImportAgentActionsRequest>,
) -> Result<Json<Vec<AgentActionInput>>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    Ok(Json(parse_openapi_actions(body.openapi, body.base_url)?))
}

fn parse_openapi_actions(
    raw: serde_json::Value,
    base_override: Option<String>,
) -> Result<Vec<AgentActionInput>, ApiError> {
    let document = match raw {
        serde_json::Value::String(raw) => parse_openapi_document(&raw)?,
        value => value,
    };
    let root = document.as_object().ok_or_else(|| {
        ApiError::bad_request("invalid_openapi", "OpenAPI document must be an object")
    })?;
    let version = root
        .get("openapi")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if !version.starts_with("3.") {
        return Err(ApiError::bad_request(
            "unsupported_openapi",
            "only OpenAPI 3.x JSON or YAML documents are supported",
        ));
    }
    let base = base_override
        .or_else(|| {
            root.get("servers")
                .and_then(serde_json::Value::as_array)
                .and_then(|servers| servers.first())
                .and_then(|server| server.get("url"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .ok_or_else(|| {
            ApiError::bad_request(
                "missing_openapi_server",
                "OpenAPI servers[0].url or base_url is required",
            )
        })?;
    let base = base.trim().trim_end_matches('/').to_owned();
    validate_agent_action_url(&base)?;
    let paths = root
        .get("paths")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| {
            ApiError::bad_request("invalid_openapi", "OpenAPI paths object is required")
        })?;
    let mut actions = Vec::new();
    let mut names = Vec::new();
    for (path, item) in paths {
        let Some(path_item) = resolve_openapi_object(&document, item, "path item")? else {
            continue;
        };
        let shared_parameters = path_item
            .get("parameters")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for method in ["get", "post", "put", "patch", "delete", "head"] {
            let Some(operation_value) = path_item.get(method) else {
                continue;
            };
            let Some(operation) = resolve_openapi_object(&document, operation_value, "operation")?
            else {
                continue;
            };
            if actions.len() >= MAX_AGENT_ACTIONS {
                return Err(ApiError::bad_request(
                    "too_many_agent_actions",
                    format!("OpenAPI document has more than {MAX_AGENT_ACTIONS} operations"),
                ));
            }
            let fallback = format!("{}_{}", method, path.trim_matches('/'));
            let mut name = sanitize_action_name(
                operation
                    .get("operationId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&fallback),
            );
            let base_name = name.clone();
            let mut suffix = 2usize;
            while names.iter().any(|existing| existing == &name) {
                let suffix_text = format!("_{suffix}");
                let mut shortened: String = base_name
                    .chars()
                    .take(64usize.saturating_sub(suffix_text.len()))
                    .collect();
                shortened.push_str(&suffix_text);
                name = shortened;
                suffix += 1;
            }
            names.push(name.clone());
            let description = operation
                .get("description")
                .or_else(|| operation.get("summary"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{} {}", method.to_ascii_uppercase(), path));
            let mut parameters: Vec<AgentActionParameter> = Vec::new();
            let operation_parameters = operation
                .get("parameters")
                .and_then(serde_json::Value::as_array)
                .cloned()
                .unwrap_or_default();
            for parameter in shared_parameters.iter().chain(operation_parameters.iter()) {
                let Some(object) = resolve_openapi_object(&document, parameter, "parameter")?
                else {
                    continue;
                };
                let Some(parameter_name) = object.get("name").and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let Some(location) = object.get("in").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if !matches!(location, "path" | "query" | "header") {
                    continue;
                }
                let schema = object
                    .get("schema")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({"type": "string"}));
                let schema = resolve_openapi_schema(&document, &schema)?;
                let parsed = AgentActionParameter {
                    name: parameter_name.trim().to_owned(),
                    location: location.to_owned(),
                    description: object
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    required: location == "path"
                        || object
                            .get("required")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    schema,
                };
                if let Some(existing) = parameters.iter_mut().find(|item| item.name == parsed.name)
                {
                    *existing = parsed;
                } else {
                    parameters.push(parsed);
                }
            }
            let request_body = match operation.get("requestBody") {
                Some(value) => resolve_openapi_object(&document, value, "request body")?,
                None => None,
            };
            let request_body_required = request_body
                .and_then(|body| body.get("required"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let request_body_schema = request_body
                .and_then(|body| body.get("content"))
                .and_then(serde_json::Value::as_object)
                .and_then(|content| {
                    content
                        .get("application/json")
                        .or_else(|| content.values().next())
                })
                .and_then(|media| media.get("schema"))
                .cloned()
                .map(|schema| resolve_openapi_schema(&document, &schema))
                .transpose()?;
            actions.push(AgentActionInput {
                name,
                description,
                method: method.to_ascii_uppercase(),
                url: format!(
                    "{base}{}",
                    if path.starts_with('/') {
                        path.clone()
                    } else {
                        format!("/{path}")
                    }
                ),
                parameters,
                request_body: request_body_schema,
                request_body_required,
                auth_type: AgentActionAuthType::None,
                auth_name: None,
                auth_location: None,
                auth_secret: None,
                clear_auth_secret: false,
                oauth_authorization_url: None,
                oauth_token_url: None,
                oauth_client_id: None,
                oauth_client_secret: None,
                oauth_scopes: Vec::new(),
                oauth_token_exchange_method: None,
                clear_oauth_client_secret: false,
            });
        }
    }
    if actions.is_empty() {
        return Err(ApiError::bad_request(
            "empty_openapi",
            "OpenAPI document contains no supported operations",
        ));
    }
    normalize_agent_actions(actions)
}

const MAX_OPENAPI_REF_DEPTH: usize = 32;
const MAX_OPENAPI_SCHEMA_DEPTH: usize = 64;

fn parse_openapi_document(raw: &str) -> Result<serde_json::Value, ApiError> {
    serde_yaml_ng::from_str(raw).map_err(|err| {
        ApiError::bad_request(
            "invalid_openapi",
            format!("OpenAPI document is not valid JSON or YAML: {err}"),
        )
    })
}

fn openapi_reference_target<'a>(
    root: &'a serde_json::Value,
    reference: &str,
    context: &str,
) -> Result<&'a serde_json::Value, ApiError> {
    let Some(fragment) = reference.strip_prefix('#') else {
        return Err(ApiError::bad_request(
            "external_openapi_ref_unsupported",
            format!("{context} $ref must reference the local document: {reference}"),
        ));
    };
    if fragment.is_empty() {
        return Ok(root);
    }
    if !fragment.starts_with('/') {
        return Err(ApiError::bad_request(
            "invalid_openapi_ref",
            format!("{context} $ref has an invalid JSON pointer: {reference}"),
        ));
    }
    let pointer = decode_openapi_fragment(fragment)?;
    root.pointer(&pointer).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_openapi_ref",
            format!("{context} $ref target does not exist: {reference}"),
        )
    })
}

fn decode_openapi_fragment(fragment: &str) -> Result<String, ApiError> {
    let bytes = fragment.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err(ApiError::bad_request(
                    "invalid_openapi_ref",
                    "OpenAPI $ref contains an incomplete percent escape",
                ));
            }
            let high = openapi_hex_digit(bytes[index + 1]).ok_or_else(|| {
                ApiError::bad_request(
                    "invalid_openapi_ref",
                    "OpenAPI $ref contains an invalid percent escape",
                )
            })?;
            let low = openapi_hex_digit(bytes[index + 2]).ok_or_else(|| {
                ApiError::bad_request(
                    "invalid_openapi_ref",
                    "OpenAPI $ref contains an invalid percent escape",
                )
            })?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| {
        ApiError::bad_request("invalid_openapi_ref", "OpenAPI $ref contains invalid UTF-8")
    })
}

fn openapi_hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn resolve_openapi_object<'a>(
    root: &'a serde_json::Value,
    value: &'a serde_json::Value,
    context: &str,
) -> Result<Option<&'a serde_json::Map<String, serde_json::Value>>, ApiError> {
    let mut current = value;
    let mut seen = Vec::new();
    loop {
        let Some(object) = current.as_object() else {
            return Ok(None);
        };
        let Some(reference_value) = object.get("$ref") else {
            return Ok(Some(object));
        };
        let reference = reference_value.as_str().ok_or_else(|| {
            ApiError::bad_request(
                "invalid_openapi_ref",
                format!("{context} $ref must be a string"),
            )
        })?;
        if seen.iter().any(|item| item == reference) {
            return Err(ApiError::bad_request(
                "cyclic_openapi_ref",
                format!("{context} contains a cyclic $ref: {reference}"),
            ));
        }
        if seen.len() >= MAX_OPENAPI_REF_DEPTH {
            return Err(ApiError::bad_request(
                "openapi_ref_depth_exceeded",
                format!("{context} exceeds the maximum $ref depth"),
            ));
        }
        seen.push(reference.to_owned());
        current = openapi_reference_target(root, reference, context)?;
    }
}

fn resolve_openapi_schema(
    root: &serde_json::Value,
    schema: &serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    resolve_openapi_schema_inner(root, schema, &mut Vec::new(), 0)
}

fn resolve_openapi_schema_inner(
    root: &serde_json::Value,
    schema: &serde_json::Value,
    refs: &mut Vec<String>,
    depth: usize,
) -> Result<serde_json::Value, ApiError> {
    if depth > MAX_OPENAPI_SCHEMA_DEPTH {
        return Err(ApiError::bad_request(
            "openapi_schema_depth_exceeded",
            "OpenAPI schema exceeds the maximum nesting depth",
        ));
    }
    let Some(object) = schema.as_object() else {
        return Ok(schema.clone());
    };
    if let Some(reference_value) = object.get("$ref") {
        let reference = reference_value.as_str().ok_or_else(|| {
            ApiError::bad_request("invalid_openapi_ref", "schema $ref must be a string")
        })?;
        if refs.iter().any(|item| item == reference) {
            let mut fallback = serde_json::Map::new();
            if let Some(description) = object.get("description") {
                fallback.insert("description".to_owned(), description.clone());
            }
            return Ok(serde_json::Value::Object(fallback));
        }
        if refs.len() >= MAX_OPENAPI_REF_DEPTH {
            return Err(ApiError::bad_request(
                "openapi_ref_depth_exceeded",
                "OpenAPI schema exceeds the maximum $ref depth",
            ));
        }
        refs.push(reference.to_owned());
        let target = openapi_reference_target(root, reference, "schema")?;
        let mut resolved = resolve_openapi_schema_inner(root, target, refs, depth + 1)?;
        if let Some(resolved_object) = resolved.as_object_mut() {
            for (key, value) in object {
                if key == "$ref" {
                    continue;
                }
                let sibling = resolve_openapi_schema_keyword(root, key, value, refs, depth + 1)?;
                resolved_object.insert(key.clone(), sibling);
            }
        }
        refs.pop();
        return Ok(resolved);
    }
    let mut resolved = serde_json::Map::with_capacity(object.len());
    for (key, value) in object {
        resolved.insert(
            key.clone(),
            resolve_openapi_schema_keyword(root, key, value, refs, depth + 1)?,
        );
    }
    Ok(serde_json::Value::Object(resolved))
}

fn resolve_openapi_schema_keyword(
    root: &serde_json::Value,
    key: &str,
    value: &serde_json::Value,
    refs: &mut Vec<String>,
    depth: usize,
) -> Result<serde_json::Value, ApiError> {
    match key {
        "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas" => {
            let Some(schemas) = value.as_object() else {
                return Ok(value.clone());
            };
            let mut resolved = serde_json::Map::with_capacity(schemas.len());
            for (name, schema) in schemas {
                resolved.insert(
                    name.clone(),
                    resolve_openapi_schema_inner(root, schema, refs, depth)?,
                );
            }
            Ok(serde_json::Value::Object(resolved))
        }
        "allOf" | "oneOf" | "anyOf" | "prefixItems" => {
            let Some(items) = value.as_array() else {
                return Ok(value.clone());
            };
            let mut resolved = Vec::with_capacity(items.len());
            for item in items {
                resolved.push(resolve_openapi_schema_inner(root, item, refs, depth)?);
            }
            Ok(serde_json::Value::Array(resolved))
        }
        "items"
        | "contains"
        | "additionalProperties"
        | "propertyNames"
        | "not"
        | "if"
        | "then"
        | "else"
        | "unevaluatedItems"
        | "unevaluatedProperties" => {
            if value.is_boolean() {
                Ok(value.clone())
            } else {
                resolve_openapi_schema_inner(root, value, refs, depth)
            }
        }
        "example" | "examples" | "default" | "enum" | "const" => Ok(value.clone()),
        _ => resolve_openapi_schema_inner(root, value, refs, depth),
    }
}

fn sanitize_action_name(raw: &str) -> String {
    let mut name = raw
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    while name.starts_with('_') {
        name.remove(0);
    }
    while name.ends_with('_') {
        name.pop();
    }
    if name.len() > 64 {
        name.truncate(64);
    }
    if name.is_empty() {
        "action".to_owned()
    } else {
        name
    }
}

/// `GET /agents/{id}/versions` — immutable revisions of an agent, newest first.
pub async fn list_agent_versions(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<lanting_store::AgentId>,
) -> Result<Json<Vec<AgentVersionView>>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    Ok(Json(
        state
            .backend
            .list_agent_versions(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                agent_id,
            )
            .await?,
    ))
}

/// `POST /agents/{id}/versions/{version}/restore` — restores a revision by
/// creating a new current revision from the requested snapshot.
pub async fn restore_agent_version(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((agent_id, version)): Path<(lanting_store::AgentId, i32)>,
) -> Result<Json<AgentView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    if version < 1 {
        return Err(ApiError::bad_request(
            "invalid_agent_version",
            "agent version must be at least 1",
        ));
    }
    let agent = state
        .backend
        .restore_agent_version(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            agent_id,
            version,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.version.restore",
        )
        .await;
    Ok(Json(agent))
}

/// Request body of `POST /agents/{id}/shares`.
#[derive(Debug, Default, Deserialize)]
pub struct CreateAgentShareRequest {
    #[serde(default)]
    pub expires_in_hours: Option<u32>,
}

/// `POST /agents/{id}/shares` — creates a revocable public share link.
pub async fn create_agent_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<lanting_store::AgentId>,
    Json(body): Json<CreateAgentShareRequest>,
) -> Result<(StatusCode, Json<CreatedAgentShareView>), ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let expires_at = share_expiry(body.expires_in_hours)?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let share = state
        .backend
        .create_agent_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            agent_id,
            &hash_share_token(&token),
            expires_at,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.share.create",
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(CreatedAgentShareView {
            share,
            path: format!("/agent-shares/{token}"),
            token,
        }),
    ))
}

/// `GET /agents/{id}/shares` — share metadata for one Agent.
pub async fn list_agent_shares(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<lanting_store::AgentId>,
) -> Result<Json<Vec<AgentShareView>>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    Ok(Json(
        state
            .backend
            .list_agent_shares(principal.tenant_id, principal.space_id, agent_id)
            .await?,
    ))
}

/// `DELETE /agent-shares/{id}` — revokes an Agent share link.
pub async fn revoke_agent_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(share_id): Path<Uuid>,
) -> Result<Json<AgentShareView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let share = state
        .backend
        .revoke_agent_share(principal.tenant_id, principal.space_id, share_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.share.revoke",
        )
        .await;
    Ok(Json(share))
}

async fn resolve_public_agent_share(
    state: &AppState,
    token: &str,
) -> Result<PublicAgentShareView, ApiError> {
    if !valid_share_token(token) {
        return Err(ApiError::not_found("Agent share not found"));
    }
    state
        .backend
        .public_agent_share(&hash_share_token(token))
        .await?
        .ok_or_else(|| ApiError::not_found("Agent share not found"))
}

/// `GET /agent-shares/{token}` — public HTML profile for an Agent share.
pub async fn public_agent_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_agent_share(&state, &token).await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_agent_share(&profile, &token)),
    )
        .into_response())
}

/// `GET /agent-shares/{token}/json` — public, non-secret Agent profile.
pub async fn public_agent_share_json(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let profile = resolve_public_agent_share(&state, &token).await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(profile)).into_response())
}

/// `POST /agent-shares/{token}/install` — installs a shared Agent into the
/// authenticated caller's active space.
pub async fn install_agent_share(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(token): Path<String>,
) -> Result<(StatusCode, Json<AgentView>), ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    if !valid_share_token(&token) {
        return Err(ApiError::not_found("Agent share not found"));
    }
    let agent = state
        .backend
        .install_agent_share(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &hash_share_token(&token),
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.share.install",
        )
        .await;
    Ok((StatusCode::CREATED, Json(agent)))
}

fn render_public_agent_share(profile: &PublicAgentShareView, token: &str) -> String {
    let starters = if profile.conversation_starters.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Conversation starters</h2><ul>{}</ul></section>",
            profile
                .conversation_starters
                .iter()
                .map(|starter| format!("<li>{}</li>", escape_html(starter)))
                .collect::<Vec<_>>()
                .join("")
        )
    };
    let capabilities = profile
        .tools
        .iter()
        .map(|tool| escape_html(tool))
        .chain(
            profile
                .skills
                .iter()
                .map(|skill| format!("skill:{}", escape_html(skill))),
        )
        .chain(
            profile
                .actions
                .iter()
                .map(|action| format!("action:{}", escape_html(action))),
        )
        .collect::<Vec<_>>();
    let capabilities = if capabilities.is_empty() {
        "Standard chat".to_owned()
    } else {
        capabilities.join(" · ")
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{name} · Lanting</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:760px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:32px;margin:8px 0 12px}}\
         .eyebrow{{color:#6b7280;font-size:13px;text-transform:uppercase;letter-spacing:.04em}}\
         section{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         h2{{font-size:14px;margin:0 0 10px}}p{{margin:8px 0}}ul{{margin:0;padding-left:20px}}\
         pre{{white-space:pre-wrap;overflow-wrap:anywhere;background:#111827;color:#f9fafb;padding:14px;border-radius:8px}}\
         footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main>\
         <p class=\"eyebrow\">Lanting Agent · v{version}</p><h1>{name}</h1><p>{description}</p>\
         {starters}<section><h2>Capabilities</h2><p>{capabilities}</p></section>\
         <section><h2>Install</h2><p>Open Lanting and paste this token into Agents → Install shared Agent.</p>\
         <pre>{token}</pre></section><footer>Shared from Lanting. Instructions and private knowledge remain hidden.</footer>\
         </main></body></html>",
        name = escape_html(&profile.name),
        version = profile.version,
        description = escape_html(&profile.description),
        starters = starters,
        capabilities = capabilities,
        token = escape_html(token),
    )
}

/// `DELETE /agents/{id}`.
pub async fn delete_agent(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<lanting_store::AgentId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    state
        .backend
        .delete_agent(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            agent_id,
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

const MAX_AGENT_STORE_QUERY_CHARS: usize = 100;
const MAX_AGENT_STORE_TAGS: usize = 8;
const MAX_AGENT_STORE_TAG_CHARS: usize = 32;

fn default_agent_store_category() -> String {
    "other".to_owned()
}

fn normalize_agent_store_category(raw: &str) -> Result<String, ApiError> {
    let category = raw.trim().to_ascii_lowercase();
    if AGENT_STORE_CATEGORIES.contains(&category.as_str()) {
        Ok(category)
    } else {
        Err(ApiError::bad_request(
            "invalid_agent_store_category",
            format!(
                "agent store category must be one of {}",
                AGENT_STORE_CATEGORIES.join(", ")
            ),
        ))
    }
}

fn normalize_agent_store_tags(raw: Vec<String>) -> Result<Vec<String>, ApiError> {
    let mut tags = Vec::new();
    for value in raw {
        let tag = value.trim();
        if tag.is_empty() {
            continue;
        }
        if tag.chars().count() > MAX_AGENT_STORE_TAG_CHARS || tag.chars().any(char::is_control) {
            return Err(ApiError::bad_request(
                "invalid_agent_store_tag",
                format!(
                    "agent store tags must be at most {MAX_AGENT_STORE_TAG_CHARS} characters without control characters"
                ),
            ));
        }
        if !tags.iter().any(|existing| existing == tag) {
            tags.push(tag.to_owned());
        }
    }
    if tags.len() > MAX_AGENT_STORE_TAGS {
        return Err(ApiError::bad_request(
            "too_many_agent_store_tags",
            format!("an Agent Store listing may have at most {MAX_AGENT_STORE_TAGS} tags"),
        ));
    }
    Ok(tags)
}

/// Request body of `PUT /agents/{id}/store`.
#[derive(Debug, Deserialize)]
pub struct PublishAgentStoreRequest {
    #[serde(default = "default_agent_store_category")]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Workspace controls for Agent Store browsing and publishing.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct AgentStorePolicyView {
    /// Whether members may browse, install and favorite external Agents.
    pub browsing_enabled: bool,
    /// Whether members may publish Agents to the public catalog.
    pub publishing_enabled: bool,
}

async fn ensure_agent_store_allowed(
    state: &AppState,
    principal: Principal,
    publishing: bool,
) -> Result<(), ApiError> {
    let settings = state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?;
    if publishing && !settings.agent_store_publishing_enabled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "agent_store_publishing_disabled",
            "Agent Store publishing is disabled for this workspace",
        ));
    }
    if !publishing && !settings.agent_store_browsing_enabled {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "agent_store_disabled",
            "Agent Store browsing is disabled for this workspace",
        ));
    }
    Ok(())
}

/// `GET /agent-store/policy` — effective Agent Store controls.
pub async fn get_agent_store_policy(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<AgentStorePolicyView>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    let settings = state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?;
    Ok(Json(AgentStorePolicyView {
        browsing_enabled: settings.agent_store_browsing_enabled,
        publishing_enabled: settings.agent_store_publishing_enabled,
    }))
}

/// `GET /agents/{id}/store` — listing managed by one source Agent.
pub async fn get_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<AgentId>,
) -> Result<Json<Option<AgentStoreListingView>>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    Ok(Json(
        state
            .backend
            .get_agent_store_listing(principal.tenant_id, principal.space_id, agent_id)
            .await?,
    ))
}

/// `PUT /agents/{id}/store` — publishes or refreshes one Agent listing.
pub async fn publish_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<AgentId>,
    Json(body): Json<PublishAgentStoreRequest>,
) -> Result<Json<AgentStoreListingView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    ensure_agent_store_allowed(&state, principal, true).await?;
    let category = normalize_agent_store_category(&body.category)?;
    let tags = normalize_agent_store_tags(body.tags)?;
    let listing = state
        .backend
        .publish_agent_store_listing(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            agent_id,
            &category,
            &tags,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.store.publish",
        )
        .await;
    Ok(Json(listing))
}

/// `DELETE /agents/{id}/store` — removes one Agent from the public catalog.
pub async fn unpublish_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<AgentId>,
) -> Result<Json<AgentStoreListingView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let listing = state
        .backend
        .unpublish_agent_store_listing(principal.tenant_id, principal.space_id, agent_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.store.unpublish",
        )
        .await;
    Ok(Json(listing))
}

/// Query of `GET /agent-store`.
#[derive(Debug, Default, Deserialize)]
pub struct AgentStoreQuery {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
    #[serde(default)]
    pub favorites: Option<bool>,
}

/// `GET /agent-store` — searches the public Agent catalog.
pub async fn list_agent_store(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Query(query): Query<AgentStoreQuery>,
) -> Result<Json<Vec<AgentStoreListingView>>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    let search = query.q.unwrap_or_default().trim().to_owned();
    if search.chars().count() > MAX_AGENT_STORE_QUERY_CHARS {
        return Err(ApiError::bad_request(
            "agent_store_query_too_long",
            format!("agent store query must be at most {MAX_AGENT_STORE_QUERY_CHARS} characters"),
        ));
    }
    let category = query
        .category
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_agent_store_category)
        .transpose()?;
    let sort = match query
        .sort
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("popular")
        .to_ascii_lowercase()
        .as_str()
    {
        "popular" => AgentStoreSort::Popular,
        "newest" => AgentStoreSort::Newest,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_agent_store_sort",
                "agent store sort must be popular or newest",
            ));
        }
    };
    let limit = query.limit.unwrap_or(20);
    if !(1..=50).contains(&limit) {
        return Err(ApiError::bad_request(
            "invalid_agent_store_limit",
            "agent store limit must be between 1 and 50",
        ));
    }
    let offset = query.offset.unwrap_or(0);
    if offset < 0 {
        return Err(ApiError::bad_request(
            "invalid_agent_store_offset",
            "agent store offset must not be negative",
        ));
    }
    Ok(Json(
        state
            .backend
            .list_agent_store(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                AgentStoreFilter {
                    query: search,
                    category,
                    sort,
                    limit,
                    offset,
                    favorites_only: query.favorites.unwrap_or(false),
                },
            )
            .await?,
    ))
}

/// `GET /agent-store/{id}` — public catalog detail for one listing.
pub async fn get_agent_store_listing_public(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Json<AgentStoreListingView>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    Ok(Json(
        state
            .backend
            .get_public_agent_store_listing(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                listing_id,
            )
            .await?,
    ))
}

/// `GET /agent-store/{id}/public` — anonymous shareable Agent Store page.
pub async fn public_agent_store_page(
    State(state): State<AppState>,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Response, ApiError> {
    let listing = state
        .backend
        .get_public_agent_store_listing_anonymous(listing_id)
        .await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Html(render_public_agent_store_page(&listing)),
    )
        .into_response())
}

/// `GET /agent-store/{id}/public.json` — anonymous public Store metadata.
pub async fn public_agent_store_json(
    State(state): State<AppState>,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Response, ApiError> {
    let listing = state
        .backend
        .get_public_agent_store_listing_anonymous(listing_id)
        .await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(listing)).into_response())
}

fn render_public_agent_store_page(listing: &AgentStoreListingView) -> String {
    let name = escape_html(&listing.name);
    let role = listing.role.trim();
    let role = if role.is_empty() {
        String::new()
    } else {
        format!(" · {}", escape_html(role))
    };
    let description = escape_html(&listing.description);
    let creator = escape_html(&listing.creator_name);
    let category = escape_html(&listing.category);
    let verified = if listing.creator_domain_verified {
        " · Verified publisher"
    } else {
        ""
    };
    let website = listing
        .creator_website
        .as_deref()
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .map(|url| {
            format!(
                " · <a href=\"{}\" rel=\"nofollow noopener\">{}</a>",
                escape_html(url),
                escape_html(listing.creator_domain.as_deref().unwrap_or(url))
            )
        })
        .unwrap_or_default();
    let tags = if listing.tags.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Tags</h2><p>{}</p></section>",
            listing
                .tags
                .iter()
                .map(|tag| escape_html(tag))
                .collect::<Vec<_>>()
                .join(" · ")
        )
    };
    let starters = if listing.conversation_starters.is_empty() {
        String::new()
    } else {
        format!(
            "<section><h2>Conversation starters</h2><ul>{}</ul></section>",
            listing
                .conversation_starters
                .iter()
                .map(|starter| format!("<li>{}</li>", escape_html(starter)))
                .collect::<Vec<_>>()
                .join("")
        )
    };
    let capabilities = listing
        .tools
        .iter()
        .map(|tool| escape_html(tool))
        .chain(
            listing
                .skills
                .iter()
                .map(|skill| format!("skill:{}", escape_html(skill))),
        )
        .chain(
            listing
                .mcp_servers
                .iter()
                .map(|server| format!("mcp:{}", escape_html(server))),
        )
        .chain(
            listing
                .actions
                .iter()
                .map(|action| format!("action:{}", escape_html(action))),
        )
        .collect::<Vec<_>>();
    let capabilities = if capabilities.is_empty() {
        "Standard chat".to_owned()
    } else {
        capabilities.join(" · ")
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"index,follow\">\
         <meta name=\"description\" content=\"{description}\">\
         <meta property=\"og:type\" content=\"website\">\
         <meta property=\"og:title\" content=\"{name} · Lanting\">\
         <meta property=\"og:description\" content=\"{description}\">\
         <title>{name} · Lanting Agent Store</title>\
         <style>body{{margin:0;background:#f6f7f9;color:#111827;font:16px/1.55 system-ui,sans-serif}}\
         main{{max-width:760px;margin:0 auto;padding:40px 20px 72px}}h1{{font-size:32px;margin:8px 0 12px}}\
         .eyebrow{{color:#6b7280;font-size:13px;text-transform:uppercase;letter-spacing:.04em}}\
         .meta{{color:#6b7280;font-size:14px}}section{{background:#fff;border:1px solid #e5e7eb;border-radius:8px;padding:18px 20px;margin:18px 0}}\
         h2{{font-size:14px;margin:0 0 10px}}p{{margin:8px 0}}ul{{margin:0;padding-left:20px}}\
         a{{color:#2563eb}}footer{{color:#6b7280;font-size:13px;margin-top:28px}}</style></head><body><main>\
         <p class=\"eyebrow\">Lanting Agent Store · v{version}</p><h1>{name}</h1><p>{description}</p>\
         <p class=\"meta\">By {creator}{verified}{website}{role} · {category} · {installs} installs · {runs} runs</p>\
         {starters}{tags}<section><h2>Capabilities</h2><p>{capabilities}</p></section>\
         <footer>Published on Lanting Agent Store. Private instructions and knowledge remain hidden.</footer>\
         </main></body></html>",
        version = listing.version,
        installs = listing.install_count,
        runs = listing.run_count,
    )
}

/// `POST /agent-store/{id}/install` — installs a published listing into the
/// caller's current space. Repeated installs return the existing copy.
pub async fn install_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<(StatusCode, Json<AgentView>), ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    let agent = state
        .backend
        .install_agent_store_listing(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            listing_id,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.store.install",
        )
        .await;
    Ok((StatusCode::CREATED, Json(agent)))
}

/// `POST /agent-store/{id}/update` — explicitly applies a newer internal
/// version to the installed copy.
pub async fn update_agent_store_installation(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Json<AgentView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    let agent = state
        .backend
        .update_agent_store_installation(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            listing_id,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent.store.update",
        )
        .await;
    Ok(Json(agent))
}

/// `GET /agent-store/{id}/update-preview`
pub async fn preview_agent_store_installation_update(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Json<lanting_store::agent_store::AgentUpdatePreview>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    Ok(Json(
        state
            .backend
            .preview_agent_store_installation_update(
                principal.tenant_id,
                principal.space_id,
                listing_id,
            )
            .await?,
    ))
}

/// `POST /agent-store/{id}/update-copy` saves the upstream revision beside a
/// locally modified installation.
pub async fn save_agent_store_update_copy(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<(StatusCode, Json<AgentView>), ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    let agent = state
        .backend
        .save_agent_store_update_copy(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            listing_id,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

/// `PUT /agent-store/{id}/favorite` — adds a listing to the caller's favorites.
pub async fn favorite_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    state
        .backend
        .set_agent_store_favorite(principal.tenant_id, principal.user_id, listing_id, true)
        .await?;
    Ok(Json(serde_json::json!({"favorited": true})))
}

/// `DELETE /agent-store/{id}/favorite` — removes one personal favorite.
pub async fn unfavorite_agent_store_listing(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(listing_id): Path<AgentListingId>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    ensure_agent_store_allowed(&state, principal, false).await?;
    state
        .backend
        .set_agent_store_favorite(principal.tenant_id, principal.user_id, listing_id, false)
        .await?;
    Ok(Json(serde_json::json!({"favorited": false})))
}

/// Query of `GET /agents/{id}/store/analytics`.
#[derive(Debug, Default, Deserialize)]
pub struct AgentStoreAnalyticsQuery {
    #[serde(default)]
    pub days: Option<i64>,
}

/// `GET /agents/{id}/store/analytics` — daily installs and runs for a creator.
pub async fn get_agent_store_analytics(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(agent_id): Path<AgentId>,
    Query(query): Query<AgentStoreAnalyticsQuery>,
) -> Result<Json<AgentStoreAnalyticsView>, ApiError> {
    authorize(&state, principal, Action::ReadAgent)?;
    let days = query.days.unwrap_or(30);
    if !(1..=90).contains(&days) {
        return Err(ApiError::bad_request(
            "invalid_agent_store_days",
            "agent store analytics days must be between 1 and 90",
        ));
    }
    Ok(Json(
        state
            .backend
            .get_agent_store_analytics(principal.tenant_id, principal.space_id, agent_id, days)
            .await?,
    ))
}

/// `GET /mcp-servers` — MCP registrations of the caller's space.
pub async fn list_mcp_servers(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<McpServerView>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .list_mcp_servers(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `POST /mcp-servers`.
#[derive(Debug, Deserialize)]
pub struct CreateMcpServerRequest {
    pub name: String,
    #[serde(default = "default_mcp_transport")]
    pub transport: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<serde_json::Value>,
    #[serde(default)]
    pub bearer: Option<String>,
    #[serde(default)]
    pub oauth_enabled: bool,
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default = "default_mcp_approval")]
    pub approval_policy: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_mcp_transport() -> String {
    "http".to_owned()
}

fn default_mcp_approval() -> String {
    "ask".to_owned()
}

fn default_true() -> bool {
    true
}

/// `POST /mcp-servers` — registers an HTTP or stdio MCP server.
pub async fn create_mcp_server(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateMcpServerRequest>,
) -> Result<(StatusCode, Json<McpServerView>), ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "empty_name",
            "MCP server name is empty",
        ));
    }
    let transport = body.transport.trim().to_ascii_lowercase();
    if !matches!(transport.as_str(), "http" | "stdio") {
        return Err(ApiError::bad_request(
            "invalid_transport",
            "MCP transport must be http or stdio",
        ));
    }
    let endpoint = body
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let command = body
        .command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if transport == "http" {
        let endpoint = endpoint.as_deref().ok_or_else(|| {
            ApiError::bad_request("missing_endpoint", "HTTP MCP requires an endpoint")
        })?;
        validate_http_endpoint(endpoint)?;
        if command.is_some() {
            return Err(ApiError::bad_request(
                "invalid_mcp_config",
                "HTTP MCP must not set command",
            ));
        }
    } else {
        if endpoint.is_some() || command.is_none() {
            return Err(ApiError::bad_request(
                "invalid_mcp_config",
                "stdio MCP requires command and must not set endpoint",
            ));
        }
    }
    let approval_policy = body.approval_policy.trim().to_ascii_lowercase();
    validate_approval_policy(&approval_policy)?;
    let args = body.args.unwrap_or_else(|| serde_json::json!([]));
    if !args.is_array() {
        return Err(ApiError::bad_request(
            "invalid_mcp_args",
            "stdio args must be a JSON array",
        ));
    }
    let allowed_tools = normalize_names(body.allowed_tools);
    let view = state
        .backend
        .create_mcp_server(
            principal.tenant_id,
            principal.space_id,
            NewMcpServerInput {
                name: name.to_owned(),
                transport,
                endpoint,
                command,
                args,
                bearer: body.bearer,
                oauth_enabled: body.oauth_enabled,
                oauth_client_id: body
                    .oauth_client_id
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty()),
                allowed_tools,
                approval_policy,
                enabled: body.enabled,
            },
        )
        .await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// Request body of `PATCH /mcp-servers/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateMcpServerRequest {
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<serde_json::Value>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub approval_policy: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub oauth_enabled: Option<bool>,
}

/// `PATCH /mcp-servers/{id}`.
pub async fn update_mcp_server(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<McpServerId>,
    Json(body): Json<UpdateMcpServerRequest>,
) -> Result<Json<McpServerView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    if let Some(endpoint) = body.endpoint.as_deref() {
        validate_http_endpoint(endpoint)?;
    }
    let approval_policy = match body.approval_policy {
        Some(value) => {
            let normalized = value.trim().to_ascii_lowercase();
            validate_approval_policy(&normalized)?;
            Some(normalized)
        }
        None => None,
    };
    if body.args.as_ref().is_some_and(|args| !args.is_array()) {
        return Err(ApiError::bad_request(
            "invalid_mcp_args",
            "stdio args must be a JSON array",
        ));
    }
    let view = state
        .backend
        .update_mcp_server(
            principal.tenant_id,
            principal.user_id,
            id,
            McpServerPatchInput {
                endpoint: body.endpoint,
                command: body.command,
                args: body.args,
                allowed_tools: body.allowed_tools.map(normalize_names),
                approval_policy,
                enabled: body.enabled,
                oauth_enabled: body.oauth_enabled,
            },
        )
        .await?;
    Ok(Json(view))
}

/// `DELETE /mcp-servers/{id}`.
pub async fn delete_mcp_server(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<McpServerId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    state
        .backend
        .delete_mcp_server(principal.tenant_id, id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body of `POST /mcp-apps/call`.
#[derive(Debug, Deserialize)]
pub struct McpAppCallRequest {
    /// Namespaced MCP tool name (`mcp:<server>:<tool>`).
    pub name: String,
    /// JSON object passed as MCP tool arguments.
    #[serde(default)]
    pub arguments: serde_json::Value,
    /// Whether the user explicitly approved an `ask` policy call.
    #[serde(default)]
    pub approved: bool,
}

/// `POST /mcp-apps/call` — executes an MCP tool requested by a Widget host.
pub async fn call_mcp_app_tool(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<McpAppCallRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    authorize(&state, principal, Action::CreateRun)?;
    if !body.arguments.is_object() {
        return Err(ApiError::bad_request(
            "invalid_mcp_app_arguments",
            "arguments must be a JSON object",
        ));
    }
    Ok(Json(
        state
            .backend
            .call_mcp_app_tool(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                body.name.trim(),
                body.arguments,
                body.approved,
            )
            .await?,
    ))
}

/// Optional account metadata for an MCP OAuth authorization flow.
#[derive(Debug, Default, Deserialize)]
pub struct StartMcpOAuthRequest {
    /// User-visible account label.
    #[serde(default)]
    pub label: Option<String>,
    /// Optional non-secret account hint.
    #[serde(default)]
    pub account_hint: Option<String>,
}

/// `POST /mcp-servers/{id}/oauth/start` — starts an OAuth authorization flow.
pub async fn start_mcp_oauth(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<McpServerId>,
    headers: HeaderMap,
    body: Option<Json<StartMcpOAuthRequest>>,
) -> Result<Json<crate::mcp_oauth::McpOAuthStart>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let redirect_uri = mcp_oauth_redirect_uri(&headers)?;
    let start = state
        .backend
        .start_mcp_oauth(McpOAuthStartInput {
            tenant_id: principal.tenant_id,
            space_id: principal.space_id,
            user_id: principal.user_id,
            server_id: id,
            redirect_uri: &redirect_uri,
            label: body.label.as_deref(),
            account_hint: body.account_hint.as_deref(),
        })
        .await?;
    Ok(Json(start))
}

/// Query of the public OAuth callback.
#[derive(Debug, Deserialize)]
pub struct McpOAuthCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// `GET /mcp-servers/oauth/callback` — public authorization-code callback.
pub async fn mcp_oauth_callback(
    State(state): State<AppState>,
    Query(query): Query<McpOAuthCallbackQuery>,
) -> Response {
    if let Some(error) = query.error.as_deref().filter(|value| !value.is_empty()) {
        let detail = query.error_description.unwrap_or_else(|| error.to_owned());
        return oauth_html(
            StatusCode::BAD_REQUEST,
            "MCP 授权失败",
            &format!("授权服务器返回错误：{detail}"),
        );
    }
    let (Some(code), Some(state_token)) = (
        query.code.filter(|value| !value.is_empty()),
        query.state.filter(|value| !value.is_empty()),
    ) else {
        return oauth_html(
            StatusCode::BAD_REQUEST,
            "MCP 授权失败",
            "回调缺少 code 或 state 参数",
        );
    };
    match state.backend.complete_mcp_oauth(&code, &state_token).await {
        Ok(done) => oauth_html(
            StatusCode::OK,
            "MCP 授权成功",
            &format!(
                "已连接 {}（{}）。返回 Lanting 后点击 MCP 列表的“刷新”即可使用。",
                done.name, done.connection_label
            ),
        ),
        Err(err) => oauth_html(StatusCode::BAD_REQUEST, "MCP 授权失败", &err.to_string()),
    }
}

/// `DELETE /mcp-servers/{id}/oauth` — disconnects the stored OAuth token.
pub async fn disconnect_mcp_oauth(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<McpServerId>,
) -> Result<Json<McpServerView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    Ok(Json(
        state
            .backend
            .disconnect_mcp_oauth(principal.tenant_id, principal.user_id, id)
            .await?,
    ))
}

/// `PUT /mcp-servers/{id}/oauth/{connection_id}/default` — selects the
/// default account for future runs.
pub async fn set_default_mcp_oauth_account(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((id, connection_id)): Path<(McpServerId, Uuid)>,
) -> Result<Json<McpServerView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    Ok(Json(
        state
            .backend
            .set_default_mcp_oauth_account(
                principal.tenant_id,
                principal.user_id,
                id,
                connection_id,
            )
            .await?,
    ))
}

/// `DELETE /mcp-servers/{id}/oauth/{connection_id}` — removes one connected
/// account.
pub async fn disconnect_mcp_oauth_account(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((id, connection_id)): Path<(McpServerId, Uuid)>,
) -> Result<Json<McpServerView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    Ok(Json(
        state
            .backend
            .disconnect_mcp_oauth_account(principal.tenant_id, principal.user_id, id, connection_id)
            .await?,
    ))
}

/// `GET /github/connection` — returns the caller's GitHub connection state.
pub async fn get_github_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<GitHubConnectionView>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .get_github_connection(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `PUT /github/connection`.
#[derive(Debug, Deserialize)]
pub struct ConnectGitHubRequest {
    /// Optional GitHub site root or REST API URL.
    #[serde(default)]
    pub base_url: Option<String>,
    /// GitHub personal access token or OAuth token.
    pub token: String,
}

/// `PUT /github/connection` — validates and stores the caller's GitHub token.
pub async fn connect_github_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ConnectGitHubRequest>,
) -> Result<Json<GitHubConnectionView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let base_url = normalize_github_base_url(
        body.base_url
            .as_deref()
            .unwrap_or(crate::github::DEFAULT_GITHUB_API_URL),
    )?;
    let connection = state
        .backend
        .connect_github_connection(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            Some(&base_url),
            &body.token,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "github.connect",
        )
        .await;
    Ok(Json(connection))
}

/// `DELETE /github/connection` — removes the caller's stored GitHub token.
pub async fn disconnect_github_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<GitHubConnectionView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let connection = state
        .backend
        .disconnect_github_connection(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "github.disconnect",
        )
        .await;
    Ok(Json(connection))
}

/// `GET /gitlab/connection` — returns the caller's GitLab connection state.
pub async fn get_gitlab_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<GitLabConnectionView>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .get_gitlab_connection(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// Request body of `PUT /gitlab/connection`.
#[derive(Debug, Deserialize)]
pub struct ConnectGitLabRequest {
    /// Optional GitLab site root or v4 API URL.
    #[serde(default)]
    pub base_url: Option<String>,
    /// GitLab personal, project, or OAuth access token.
    pub token: String,
}

/// `PUT /gitlab/connection` — validates and stores the caller's GitLab token.
pub async fn connect_gitlab_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ConnectGitLabRequest>,
) -> Result<Json<GitLabConnectionView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let base_url = normalize_gitlab_base_url(
        body.base_url
            .as_deref()
            .unwrap_or(crate::gitlab::DEFAULT_GITLAB_API_URL),
    )?;
    let connection = state
        .backend
        .connect_gitlab_connection(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            Some(&base_url),
            &body.token,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "gitlab.connect",
        )
        .await;
    Ok(Json(connection))
}

/// `DELETE /gitlab/connection` — removes the caller's stored GitLab token.
pub async fn disconnect_gitlab_connection(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<GitLabConnectionView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let connection = state
        .backend
        .disconnect_gitlab_connection(principal.tenant_id, principal.space_id, principal.user_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "gitlab.disconnect",
        )
        .await;
    Ok(Json(connection))
}

/// Request body used to create or replace one managed lifecycle hook.
#[derive(Debug, Deserialize)]
pub struct AgentHookRequest {
    /// Stable display name.
    pub name: String,
    /// Lifecycle event name.
    pub event: String,
    /// Optional regex matcher.
    #[serde(default)]
    pub matcher: String,
    /// Handler type: `mcp_tool` or `command`.
    #[serde(default = "default_hook_handler_type")]
    pub handler_type: String,
    /// Connected MCP server name.
    #[serde(default)]
    pub server_name: Option<String>,
    /// MCP tool to invoke.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Shell command for command handlers.
    #[serde(default)]
    pub command: Option<String>,
    /// JSON object template for tool arguments.
    #[serde(default = "empty_json_object")]
    pub input_template: serde_json::Value,
    /// Per-hook execution timeout.
    #[serde(default = "default_hook_timeout")]
    pub timeout_secs: i32,
    /// Whether the hook is enabled.
    #[serde(default = "default_hook_enabled")]
    pub enabled: bool,
}

fn empty_json_object() -> serde_json::Value {
    serde_json::json!({})
}

fn default_hook_timeout() -> i32 {
    600
}

fn default_hook_handler_type() -> String {
    "mcp_tool".to_owned()
}

fn default_hook_enabled() -> bool {
    true
}

fn validate_agent_hook(body: AgentHookRequest) -> Result<AgentHookInput, ApiError> {
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "invalid_hook_name",
            "hook name must be between 1 and 120 characters",
        ));
    }
    if !matches!(
        body.event.as_str(),
        "SessionStart" | "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "Stop"
    ) {
        return Err(ApiError::bad_request(
            "invalid_hook_event",
            "hook event must be SessionStart, UserPromptSubmit, PreToolUse, PostToolUse or Stop",
        ));
    }
    let matcher = body.matcher.trim().to_owned();
    if matcher.chars().count() > 500 {
        return Err(ApiError::bad_request(
            "invalid_hook_matcher",
            "hook matcher must be at most 500 characters",
        ));
    }
    if !matcher.is_empty() && regex::Regex::new(&matcher).is_err() {
        return Err(ApiError::bad_request(
            "invalid_hook_matcher",
            "hook matcher must be a valid regular expression",
        ));
    }
    let handler_type = body.handler_type.trim().to_ascii_lowercase();
    let (server_name, tool_name, command) = match handler_type.as_str() {
        "mcp_tool" => {
            let server_name = body
                .server_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_hook_target",
                        "MCP hooks require server_name and tool_name",
                    )
                })?;
            let tool_name = body
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_hook_target",
                        "MCP hooks require server_name and tool_name",
                    )
                })?;
            if server_name.chars().count() > 120 || tool_name.chars().count() > 120 {
                return Err(ApiError::bad_request(
                    "invalid_hook_target",
                    "hook server_name and tool_name must be at most 120 characters",
                ));
            }
            (
                Some(server_name.to_owned()),
                Some(tool_name.to_owned()),
                None,
            )
        }
        "command" => {
            let command = body
                .command
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_hook_command",
                        "command hooks require a non-empty command",
                    )
                })?;
            if command.chars().count() > 4000 {
                return Err(ApiError::bad_request(
                    "invalid_hook_command",
                    "hook command must be at most 4000 characters",
                ));
            }
            (None, None, Some(command.to_owned()))
        }
        _ => {
            return Err(ApiError::bad_request(
                "invalid_hook_handler_type",
                "handler_type must be mcp_tool or command",
            ));
        }
    };
    if !body.input_template.is_object() || body.input_template.to_string().len() > 64 * 1024 {
        return Err(ApiError::bad_request(
            "invalid_hook_input_template",
            "input_template must be a JSON object no larger than 64 KiB",
        ));
    }
    if !(1..=600).contains(&body.timeout_secs) {
        return Err(ApiError::bad_request(
            "invalid_hook_timeout",
            "timeout_secs must be between 1 and 600",
        ));
    }
    Ok(AgentHookInput {
        name,
        event: body.event,
        matcher,
        handler_type,
        server_name,
        tool_name,
        command,
        input_template: body.input_template,
        timeout_secs: body.timeout_secs,
        enabled: body.enabled,
    })
}

/// `GET /hooks` — lists managed lifecycle hooks in the current space.
pub async fn list_agent_hooks(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<AgentHookView>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .list_agent_hooks(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// `POST /hooks` — creates one managed lifecycle hook.
pub async fn create_agent_hook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<AgentHookRequest>,
) -> Result<(StatusCode, Json<AgentHookView>), ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let input = validate_agent_hook(body)?;
    let hook = state
        .backend
        .create_agent_hook(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            input,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent_hook.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(hook)))
}

/// `PUT /hooks/{id}` — replaces one managed lifecycle hook.
pub async fn update_agent_hook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<AgentHookRequest>,
) -> Result<Json<AgentHookView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let input = validate_agent_hook(body)?;
    let hook = state
        .backend
        .update_agent_hook(principal.tenant_id, id, input)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent_hook.update",
        )
        .await;
    Ok(Json(hook))
}

/// `DELETE /hooks/{id}` — deletes one managed lifecycle hook.
pub async fn delete_agent_hook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    state
        .backend
        .delete_agent_hook(principal.tenant_id, id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "agent_hook.delete",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /agents/{id}/actions/{name}/oauth/start` — starts an Agent Action
/// authorization-code flow for the current user.
pub async fn start_agent_action_oauth(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((agent_id, action_name)): Path<(AgentId, String)>,
    headers: HeaderMap,
) -> Result<Json<crate::agent_oauth::AgentActionOAuthStart>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    let redirect_uri = agent_action_oauth_redirect_uri(&headers)?;
    let start = state
        .backend
        .start_agent_action_oauth(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            agent_id,
            &action_name,
            &redirect_uri,
        )
        .await?;
    Ok(Json(start))
}

/// Query of the public Agent Action OAuth callback.
#[derive(Debug, Deserialize)]
pub struct AgentActionOAuthCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// `GET /agent-actions/oauth/callback` — public authorization-code callback.
pub async fn agent_action_oauth_callback(
    State(state): State<AppState>,
    Query(query): Query<AgentActionOAuthCallbackQuery>,
) -> Response {
    if let Some(error) = query.error.as_deref().filter(|value| !value.is_empty()) {
        let detail = query.error_description.unwrap_or_else(|| error.to_owned());
        return oauth_html(
            StatusCode::BAD_REQUEST,
            "Action 授权失败",
            &format!("授权服务器返回错误：{detail}"),
        );
    }
    let (Some(code), Some(state_token)) = (
        query.code.filter(|value| !value.is_empty()),
        query.state.filter(|value| !value.is_empty()),
    ) else {
        return oauth_html(
            StatusCode::BAD_REQUEST,
            "Action 授权失败",
            "回调缺少 code 或 state 参数",
        );
    };
    match state
        .backend
        .complete_agent_action_oauth(&code, &state_token)
        .await
    {
        Ok(done) => oauth_html(
            StatusCode::OK,
            "Action 授权成功",
            &format!(
                "已为当前账号连接 {} / {}。返回 Lanting 后刷新 Agent 列表即可使用。",
                done.name, done.action_name
            ),
        ),
        Err(err) => oauth_html(StatusCode::BAD_REQUEST, "Action 授权失败", &err.to_string()),
    }
}

/// `DELETE /agents/{id}/actions/{name}/oauth` — disconnects the current
/// user's stored grant without affecting other space members.
pub async fn disconnect_agent_action_oauth(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((agent_id, action_name)): Path<(AgentId, String)>,
) -> Result<Json<AgentView>, ApiError> {
    authorize(&state, principal, Action::WriteAgent)?;
    Ok(Json(
        state
            .backend
            .disconnect_agent_action_oauth(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                agent_id,
                &action_name,
            )
            .await?,
    ))
}

fn mcp_oauth_redirect_uri(headers: &HeaderMap) -> Result<String, ApiError> {
    oauth_redirect_uri(headers, "/mcp-servers/oauth/callback")
}

fn agent_action_oauth_redirect_uri(headers: &HeaderMap) -> Result<String, ApiError> {
    oauth_redirect_uri(headers, "/agent-actions/oauth/callback")
}

fn oauth_redirect_uri(headers: &HeaderMap, callback_path: &str) -> Result<String, ApiError> {
    if let Ok(base) = std::env::var("LANTING_PUBLIC_URL") {
        let trimmed = base.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return Ok(format!("{trimmed}{callback_path}"));
        }
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(axum::http::header::HOST))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(
                "missing_public_url",
                "set LANTING_PUBLIC_URL or send a Host header",
            )
        })?;
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| *value == "http" || *value == "https")
        .unwrap_or("http");
    Ok(format!("{proto}://{host}{callback_path}"))
}

fn oauth_html(status: StatusCode, title: &str, message: &str) -> Response {
    let body = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title></head><body style=\"font-family:system-ui,sans-serif;max-width:36rem;margin:4rem auto;padding:0 1.5rem;line-height:1.6\"><h1>{title}</h1><p>{message}</p></body></html>",
        title = html_escape(title),
        message = html_escape(message),
    );
    (
        status,
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        )],
        body,
    )
        .into_response()
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn validate_approval_policy(value: &str) -> Result<(), ApiError> {
    if matches!(value, "auto" | "ask" | "deny") {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "invalid_approval_policy",
            "approval_policy must be auto, ask or deny",
        ))
    }
}

fn validate_http_endpoint(raw: &str) -> Result<(), ApiError> {
    let parsed = reqwest::Url::parse(raw).map_err(|_| {
        ApiError::bad_request("invalid_endpoint", "MCP endpoint is not a valid URL")
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ApiError::bad_request(
            "invalid_endpoint",
            "MCP endpoint must be an http(s) URL without embedded credentials",
        ));
    }
    if let Some(host) = parsed.host_str()
        && host.eq_ignore_ascii_case("localhost")
    {
        return Err(ApiError::bad_request(
            "invalid_endpoint",
            "MCP endpoint must not target localhost",
        ));
    }
    Ok(())
}

fn normalize_names(values: Vec<String>) -> Vec<String> {
    let mut output = Vec::new();
    for value in values {
        let value = value.trim();
        if !value.is_empty() && !output.iter().any(|existing| existing == value) {
            output.push(value.to_owned());
        }
    }
    output
}

/// `GET /skills` — imported skills of the caller's space.
pub async fn list_skills(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<SkillView>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .list_skills(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `POST /skills/import`.
#[derive(Debug, Deserialize)]
pub struct ImportSkillsRequest {
    #[serde(default)]
    pub repository_url: Option<String>,
    #[serde(default)]
    pub markdown: Option<String>,
    #[serde(default)]
    pub zip_base64: Option<String>,
    #[serde(default)]
    pub zip_name: Option<String>,
}

/// `POST /skills/import` — imports a Git repository or one SKILL.md payload.
pub async fn import_skills(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ImportSkillsRequest>,
) -> Result<(StatusCode, Json<Vec<SkillView>>), ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let mut bundles = std::collections::HashMap::<
        String,
        Vec<lanting_store::skill_bundles::SkillBundleFile>,
    >::new();
    let inputs = if let Some(zip_base64) = body.zip_base64 {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(zip_base64.trim())
            .map_err(|_| ApiError::bad_request("invalid_skill_zip", "ZIP 包不是有效的 Base64"))?;
        if bytes.len() > 20 * 1024 * 1024 {
            return Err(ApiError::bad_request(
                "skill_zip_too_large",
                "ZIP 包不能超过 20 MB",
            ));
        }
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|_| ApiError::bad_request("invalid_skill_zip", "无法读取 Skill ZIP 包"))?;
        if archive.len() > 256 {
            return Err(ApiError::bad_request(
                "skill_zip_too_many_files",
                "ZIP 包最多包含 256 个文件",
            ));
        }
        let mut entries = Vec::<(String, Vec<u8>)>::new();
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|_| ApiError::bad_request("invalid_skill_zip", "无法读取 ZIP 条目"))?;
            if entry.is_dir() {
                continue;
            }
            let path = entry.name().replace('\\', "/");
            if entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            {
                return Err(ApiError::bad_request(
                    "invalid_skill_zip",
                    "Skill ZIP 不能包含符号链接",
                ));
            }
            if path.is_empty()
                || path.starts_with('/')
                || path
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
            {
                return Err(ApiError::bad_request(
                    "invalid_skill_zip",
                    "Skill ZIP 包含不安全的文件路径",
                ));
            }
            if entry.size() > 5 * 1024 * 1024 {
                return Err(ApiError::bad_request(
                    "skill_file_too_large",
                    "Skill 文件不能超过 5 MB",
                ));
            }
            let mut content = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut content)
                .map_err(|_| ApiError::bad_request("invalid_skill_zip", "无法读取 Skill 文件"))?;
            entries.push((path, content));
        }
        let total: usize = entries.iter().map(|(_, content)| content.len()).sum();
        if total > 20 * 1024 * 1024 {
            return Err(ApiError::bad_request(
                "skill_zip_too_large",
                "解压后的 Skill 文件总大小不能超过 20 MB",
            ));
        }
        let manifests = entries
            .iter()
            .filter_map(|(path, _)| {
                let lower = path.to_ascii_lowercase();
                (lower == "skill.md" || lower.ends_with("/skill.md")).then(|| path.clone())
            })
            .collect::<Vec<_>>();
        let mut inputs = Vec::new();
        for path in manifests {
            let (_, markdown_bytes) = entries
                .iter()
                .find(|(candidate, _)| candidate == &path)
                .expect("manifest was collected from entries");
            let markdown = String::from_utf8(markdown_bytes.clone()).map_err(|_| {
                ApiError::bad_request("invalid_skill_zip", "SKILL.md 不是有效的 UTF-8 文本")
            })?;
            let skill = lanting_skills::parse_skill_md(&markdown)
                .map_err(|err| ApiError::bad_request("invalid_skill", err.to_string()))?;
            let root = path
                .strip_suffix("SKILL.md")
                .or_else(|| path.strip_suffix("skill.md"))
                .unwrap_or("");
            let files = entries
                .iter()
                .filter_map(|(candidate, content)| {
                    let relative = candidate.strip_prefix(root)?;
                    (!relative.is_empty()).then(|| lanting_store::skill_bundles::SkillBundleFile {
                        path: relative.to_owned(),
                        mime: String::new(),
                        kind: String::new(),
                        content: content.clone(),
                    })
                })
                .collect::<Vec<_>>();
            let skill_name = skill.metadata.name.clone();
            let source = body
                .zip_name
                .as_deref()
                .map(|name| format!("zip://{name}#{path}"));
            inputs.push(skill_to_input(skill, source));
            bundles.insert(skill_name, files);
        }
        inputs
    } else if let Some(markdown) = body.markdown {
        let skill = lanting_skills::parse_skill_md(&markdown)
            .map_err(|err| ApiError::bad_request("invalid_skill", err.to_string()))?;
        bundles.insert(
            skill.metadata.name.clone(),
            vec![lanting_store::skill_bundles::SkillBundleFile {
                path: "SKILL.md".to_owned(),
                mime: "text/markdown".to_owned(),
                kind: "text".to_owned(),
                content: markdown.as_bytes().to_vec(),
            }],
        );
        vec![skill_to_input(skill, None)]
    } else if let Some(repository_url) = body.repository_url {
        import_skill_repository(repository_url.trim()).await?
    } else {
        return Err(ApiError::bad_request(
            "missing_skill_source",
            "provide repository_url, markdown, or zip_base64",
        ));
    };
    if inputs.is_empty() {
        return Err(ApiError::bad_request(
            "no_skills_found",
            "repository contains no SKILL.md",
        ));
    }
    let views = state
        .backend
        .import_skills(principal.tenant_id, principal.space_id, inputs)
        .await?;
    if let Some(store) = state.store.as_ref() {
        for view in &views {
            let files = bundles.remove(&view.name).unwrap_or_else(|| {
                vec![lanting_store::skill_bundles::SkillBundleFile {
                    path: "SKILL.md".to_owned(),
                    mime: "text/markdown".to_owned(),
                    kind: "text".to_owned(),
                    content: view.body.as_bytes().to_vec(),
                }]
            });
            store
                .append_skill_bundle(principal.tenant_id, view.id, principal.user_id, files)
                .await
                .map_err(ApiError::from)?;
        }
    }
    Ok((StatusCode::CREATED, Json(views)))
}

fn skill_to_input(skill: lanting_skills::Skill, source_url: Option<String>) -> NewSkillInput {
    NewSkillInput {
        name: skill.metadata.name,
        description: skill.metadata.description,
        version: skill.metadata.version,
        body: skill.body,
        scripts: skill.metadata.scripts,
        assets: skill.metadata.assets,
        source_url,
    }
}

async fn import_skill_repository(url: &str) -> Result<Vec<NewSkillInput>, ApiError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| ApiError::bad_request("invalid_repository", "invalid repository URL"))?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad_request(
            "invalid_repository",
            "skill repositories must use an https URL without embedded credentials",
        ));
    }
    let temp = tempfile::tempdir().map_err(|err| {
        ApiError::internal(format!("could not create temporary directory: {err}"))
    })?;
    let target = temp.path().join("repository");
    let status = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        tokio::process::Command::new("git")
            .args(["clone", "--depth", "1", "--filter=blob:none"])
            .arg(url)
            .arg(&target)
            .env("GIT_TERMINAL_PROMPT", "0")
            .kill_on_drop(true)
            .status(),
    )
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "import_timeout",
            "skill repository clone timed out",
        )
    })?
    .map_err(|err| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "repository_unavailable",
            format!("could not run git: {err}"),
        )
    })?;
    if !status.success() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "repository_unavailable",
            "skill repository clone failed",
        ));
    }
    let skills = lanting_skills::parse_repository(&target)
        .map_err(|err| ApiError::bad_request("invalid_skill", err.to_string()))?;
    Ok(skills
        .into_iter()
        .map(|skill| skill_to_input(skill, Some(url.to_owned())))
        .collect())
}

/// `DELETE /skills/{id}`.
pub async fn delete_skill(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<SkillId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    state.backend.delete_skill(principal.tenant_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

const MAX_SKILL_NAME_CHARS: usize = 120;
const MAX_SKILL_DESCRIPTION_CHARS: usize = 2_000;
const MAX_SKILL_VERSION_CHARS: usize = 100;
const MAX_SKILL_BODY_CHARS: usize = 100_000;

/// Request body of `PATCH /skills/{id}`.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateSkillRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `PATCH /skills/{id}` — edits a skill's metadata, instructions or enabled state.
pub async fn update_skill(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<SkillId>,
    Json(body): Json<UpdateSkillRequest>,
) -> Result<Json<SkillView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let name = body.name.map(|value| value.trim().to_owned());
    if let Some(name) = name.as_deref()
        && (name.is_empty() || name.chars().count() > MAX_SKILL_NAME_CHARS)
    {
        return Err(ApiError::bad_request(
            "invalid_skill_name",
            format!("skill name must be 1..={MAX_SKILL_NAME_CHARS} characters"),
        ));
    }
    let description = body.description.map(|value| value.trim().to_owned());
    if let Some(description) = description.as_deref()
        && description.chars().count() > MAX_SKILL_DESCRIPTION_CHARS
    {
        return Err(ApiError::bad_request(
            "invalid_skill_description",
            format!("skill description must be at most {MAX_SKILL_DESCRIPTION_CHARS} characters"),
        ));
    }
    let version = body.version.map(|value| value.trim().to_owned());
    if let Some(version) = version.as_deref()
        && version.chars().count() > MAX_SKILL_VERSION_CHARS
    {
        return Err(ApiError::bad_request(
            "invalid_skill_version",
            format!("skill version must be at most {MAX_SKILL_VERSION_CHARS} characters"),
        ));
    }
    let body_text = body.body.map(|value| value.trim().to_owned());
    if let Some(text) = body_text.as_deref()
        && (text.is_empty() || text.chars().count() > MAX_SKILL_BODY_CHARS)
    {
        return Err(ApiError::bad_request(
            "invalid_skill_body",
            format!("skill instructions must be 1..={MAX_SKILL_BODY_CHARS} characters"),
        ));
    }
    let body_for_revision = body_text.clone();
    let view = state
        .backend
        .update_skill(
            principal.tenant_id,
            principal.space_id,
            id,
            SkillPatchInput {
                name,
                description,
                version,
                body: body_text,
                enabled: body.enabled,
            },
        )
        .await?;
    if let (Some(store), Some(body)) = (state.store.as_ref(), body_for_revision) {
        store
            .append_skill_instructions(principal.tenant_id, id, principal.user_id, &body)
            .await
            .map_err(ApiError::from)?;
    }
    Ok(Json(view))
}

/// `GET /space/settings` — model allowlist and other space policy.
pub async fn get_space_settings(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<SpaceSettingsView>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(
        state
            .backend
            .get_space_settings(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `PATCH /space/settings`.
#[derive(Debug, Deserialize)]
pub struct UpdateSpaceSettingsRequest {
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    /// Allowed client IP networks; an empty array removes the restriction.
    #[serde(default)]
    pub allowed_ip_cidrs: Option<Vec<String>>,
    /// Whether members may browse and install from the Agent Store.
    #[serde(default)]
    pub agent_store_browsing_enabled: Option<bool>,
    /// Whether members may publish Agents to the Agent Store.
    #[serde(default)]
    pub agent_store_publishing_enabled: Option<bool>,
    /// Workspace fallback model; `null` clears it, omitting keeps it.
    #[serde(default, deserialize_with = "double_option")]
    pub default_model: Option<Option<String>>,
    /// Workspace embedding model reference; `null` clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub embedding_model: Option<Option<String>>,
    /// Workspace speech synthesis model reference; `null` clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub speech_model: Option<Option<String>>,
    /// Workspace audio transcription model reference; `null` clears it.
    #[serde(default, deserialize_with = "double_option")]
    pub transcription_model: Option<Option<String>>,
    /// Instructions injected into every run in the workspace.
    #[serde(default)]
    pub workspace_instructions: Option<String>,
    /// Retention days; `null` clears the policy, omitting keeps it.
    #[serde(default, deserialize_with = "double_option")]
    pub retention_days: Option<Option<i32>>,
    /// Daily run quota; `null` inherits the deployment default, omitting keeps it.
    #[serde(default, deserialize_with = "double_option")]
    pub run_quota_per_day: Option<Option<i32>>,
    /// Per-member daily run quota; `null` removes the member limit.
    #[serde(default, deserialize_with = "double_option")]
    pub member_run_quota_per_day: Option<Option<i32>>,
    /// Enables or disables the legal hold when present.
    #[serde(default)]
    pub legal_hold: Option<bool>,
    /// Human-readable legal hold reason.
    #[serde(default)]
    pub legal_hold_reason: Option<String>,
}

/// `PATCH /space/settings`.
pub async fn update_space_settings(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<UpdateSpaceSettingsRequest>,
) -> Result<Json<SpaceSettingsView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let allowed = body.allowed_models.map(normalize_names);
    if let Some(allowed) = &allowed {
        for model in allowed {
            if lanting_provider::parse_model_reference(model).is_none() {
                return Err(ApiError::bad_request(
                    "unknown_model",
                    format!("model {model} must reference a configured model"),
                ));
            }
        }
    }
    let default_model = match body.default_model {
        Some(Some(raw)) => {
            let raw = raw.trim();
            if raw.is_empty() {
                Some(None)
            } else {
                if lanting_provider::parse_model_reference(raw).is_none() {
                    return Err(ApiError::bad_request(
                        "unknown_model",
                        "default_model must reference a configured model",
                    ));
                }
                Some(Some(raw.to_owned()))
            }
        }
        Some(None) => Some(None),
        None => None,
    };
    let normalize_function_model = |value: Option<Option<String>>, field: &str| match value {
        Some(Some(raw)) if !raw.trim().is_empty() => {
            if lanting_provider::parse_model_reference(raw.trim()).is_none() {
                return Err(ApiError::bad_request(
                    "unknown_model",
                    format!("{field} must reference a configured model"),
                ));
            }
            Ok(Some(Some(raw.trim().to_owned())))
        }
        Some(_) => Ok(Some(None)),
        None => Ok(None),
    };
    let embedding_model = normalize_function_model(body.embedding_model, "embedding_model")?;
    let speech_model = normalize_function_model(body.speech_model, "speech_model")?;
    let transcription_model =
        normalize_function_model(body.transcription_model, "transcription_model")?;
    let workspace_instructions = body
        .workspace_instructions
        .map(|value| value.trim().to_owned());
    if workspace_instructions
        .as_ref()
        .is_some_and(|value| value.chars().count() > 8000 || value.contains('\0'))
    {
        return Err(ApiError::bad_request(
            "invalid_workspace_instructions",
            "workspace_instructions must be at most 8000 characters and contain no NUL",
        ));
    }
    let allowed_ip_cidrs = body
        .allowed_ip_cidrs
        .map(normalize_names)
        .map(|values| normalize_ip_allowlist(&values))
        .transpose()
        .map_err(|message| ApiError::bad_request("invalid_ip_allowlist", message))?;
    if let Some(Some(days)) = body.retention_days
        && !(1..=3650).contains(&days)
    {
        return Err(ApiError::bad_request(
            "invalid_retention_days",
            "retention_days must be between 1 and 3650, or null",
        ));
    }
    if let Some(Some(limit)) = body.run_quota_per_day
        && !(1..=1_000_000).contains(&limit)
    {
        return Err(ApiError::bad_request(
            "invalid_run_quota_per_day",
            "run_quota_per_day must be between 1 and 1000000, or null",
        ));
    }
    if let Some(Some(limit)) = body.member_run_quota_per_day
        && !(1..=1_000_000).contains(&limit)
    {
        return Err(ApiError::bad_request(
            "invalid_member_run_quota_per_day",
            "member_run_quota_per_day must be between 1 and 1000000, or null",
        ));
    }
    let legal_hold_reason = body
        .legal_hold_reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if legal_hold_reason.is_some_and(|reason| reason.chars().count() > 1000) {
        return Err(ApiError::bad_request(
            "invalid_legal_hold_reason",
            "legal_hold_reason must be at most 1000 characters",
        ));
    }
    if body.legal_hold.is_none() && legal_hold_reason.is_some() {
        return Err(ApiError::bad_request(
            "invalid_legal_hold",
            "legal_hold must be provided with legal_hold_reason",
        ));
    }
    let previous = state
        .backend
        .get_space_settings(principal.tenant_id, principal.space_id)
        .await?;
    let effective_allowed = allowed.as_ref().unwrap_or(&previous.allowed_models);
    let effective_default = default_model
        .as_ref()
        .map(|value| value.as_deref())
        .unwrap_or(previous.default_model.as_deref());
    if let Some(model) = effective_default
        && !effective_allowed.is_empty()
        && !effective_allowed.iter().any(|entry| {
            entry == model
                || lanting_provider::upstream_model_id(entry)
                    == lanting_provider::upstream_model_id(model)
        })
    {
        return Err(ApiError::bad_request(
            "default_model_not_allowed",
            format!("default model {model} is not allowed in this space"),
        ));
    }
    let workspace_defaults_changed = default_model
        .as_ref()
        .is_some_and(|value| value != &previous.default_model)
        || workspace_instructions
            .as_deref()
            .is_some_and(|value| value != previous.workspace_instructions);
    let allowed_ip_cidrs_changed = allowed_ip_cidrs
        .as_ref()
        .is_some_and(|allowed| allowed != &previous.allowed_ip_cidrs);
    let mut view = match state
        .backend
        .update_space_settings(
            principal.tenant_id,
            principal.space_id,
            allowed,
            allowed_ip_cidrs,
            body.retention_days,
            body.run_quota_per_day,
            body.member_run_quota_per_day,
            body.legal_hold,
            legal_hold_reason,
            default_model,
            workspace_instructions.as_deref(),
        )
        .await
    {
        Ok(view) => view,
        Err(lanting_store::StoreError::Conflict(message))
            if message.starts_with("default_model_not_allowed:") =>
        {
            return Err(ApiError::bad_request(
                "default_model_not_allowed",
                message.trim_start_matches("default_model_not_allowed: "),
            ));
        }
        Err(error) => return Err(error.into()),
    };
    if embedding_model.is_some() || speech_model.is_some() || transcription_model.is_some() {
        view = state
            .backend
            .update_workspace_models(
                principal.tenant_id,
                principal.space_id,
                embedding_model,
                speech_model,
                transcription_model,
            )
            .await
            .map_err(|err| match err {
                lanting_store::StoreError::Conflict(message)
                    if message.starts_with("model_configuration_") =>
                {
                    ApiError::new(StatusCode::CONFLICT, "model_configuration", message)
                }
                other => ApiError::from(other),
            })?;
    }
    let agent_store_policy_changed = body
        .agent_store_browsing_enabled
        .is_some_and(|enabled| enabled != previous.agent_store_browsing_enabled)
        || body
            .agent_store_publishing_enabled
            .is_some_and(|enabled| enabled != previous.agent_store_publishing_enabled);
    if body.agent_store_browsing_enabled.is_some() || body.agent_store_publishing_enabled.is_some()
    {
        view = state
            .backend
            .update_agent_store_policy(
                principal.tenant_id,
                principal.space_id,
                body.agent_store_browsing_enabled,
                body.agent_store_publishing_enabled,
            )
            .await?;
    }
    if let Some(enabled) = body.legal_hold {
        let changed = enabled != previous.legal_hold
            || (enabled
                && legal_hold_reason.is_some_and(|reason| reason != previous.legal_hold_reason));
        if changed {
            let action = if enabled != previous.legal_hold {
                if enabled {
                    "compliance.legal_hold.enable"
                } else {
                    "compliance.legal_hold.disable"
                }
            } else {
                "compliance.legal_hold.update"
            };
            let _ = state
                .backend
                .record_audit(
                    principal.tenant_id,
                    principal.space_id,
                    principal.user_id,
                    action,
                )
                .await;
        }
    }
    if allowed_ip_cidrs_changed {
        let _ = state
            .backend
            .record_audit(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                "space.ip_allowlist.update",
            )
            .await;
    }
    if workspace_defaults_changed {
        let _ = state
            .backend
            .record_audit(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                "space.defaults.update",
            )
            .await;
    }
    if agent_store_policy_changed {
        let _ = state
            .backend
            .record_audit(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                "agent_store.policy.update",
            )
            .await;
    }
    Ok(Json(view))
}

/// `GET /space/domains` — verified email domains of the active space.
pub async fn list_workspace_domains(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<WorkspaceDomainView>>, ApiError> {
    authorize(&state, principal, Action::ReadMember)?;
    Ok(Json(
        state
            .backend
            .list_workspace_domains(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `POST /space/domains`.
#[derive(Debug, Deserialize)]
pub struct CreateWorkspaceDomainRequest {
    /// Public domain name to verify.
    pub domain: String,
    /// Role granted to matching verified emails.
    pub auto_join_role: Role,
}

/// `POST /space/domains` — starts DNS verification for a workspace domain.
pub async fn create_workspace_domain(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateWorkspaceDomainRequest>,
) -> Result<(StatusCode, Json<WorkspaceDomainView>), ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    let domain = normalize_domain(&body.domain)
        .map_err(|message| ApiError::bad_request("invalid_workspace_domain", message))?;
    if !matches!(body.auto_join_role, Role::Member | Role::Viewer) {
        return Err(ApiError::bad_request(
            "invalid_auto_join_role",
            "auto_join_role must be member or viewer",
        ));
    }
    let view = state
        .backend
        .create_workspace_domain(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &domain,
            body.auto_join_role,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "workspace_domain.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(view)))
}

/// `POST /space/domains/{id}/verify` — checks the pending DNS TXT record.
pub async fn verify_workspace_domain(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<WorkspaceDomainView>, ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    let existing = state
        .backend
        .get_workspace_domain(principal.tenant_id, principal.space_id, id)
        .await?;
    if existing.verified {
        return Ok(Json(existing));
    }
    let token = existing.verification_token.as_deref().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "workspace_domain_verification_unavailable",
            "workspace domain has no pending verification token",
        )
    })?;
    let verified = state
        .builder_verifier
        .verify(&existing.domain, token)
        .await
        .map_err(|message| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "workspace_domain_verification_failed",
                message,
            )
        })?;
    if !verified {
        let record = existing
            .verification_record
            .as_deref()
            .unwrap_or("_lanting.<domain>");
        let value = existing
            .verification_value
            .as_deref()
            .unwrap_or("lanting-verification=<token>");
        return Err(ApiError::bad_request(
            "workspace_domain_not_verified",
            format!("add TXT record {record} with value {value} and retry"),
        ));
    }
    let view = state
        .backend
        .mark_workspace_domain_verified(principal.tenant_id, principal.space_id, id, token)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "workspace_domain.verify",
        )
        .await;
    Ok(Json(view))
}

/// `DELETE /space/domains/{id}` — removes a domain policy.
pub async fn delete_workspace_domain(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteMember)?;
    state
        .backend
        .delete_workspace_domain(principal.tenant_id, principal.space_id, id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "workspace_domain.delete",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /space/audit-webhook` — current workspace audit streaming settings.
pub async fn get_audit_webhook(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<AuditWebhookView>, ApiError> {
    authorize(&state, principal, Action::ReadAudit)?;
    Ok(Json(
        state
            .backend
            .get_audit_webhook(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `PUT /space/audit-webhook`.
#[derive(Debug, Deserialize)]
pub struct UpdateAuditWebhookRequest {
    /// Whether new audit events should be streamed.
    pub enabled: bool,
    /// Optional destination URL; omitted keeps the configured endpoint.
    #[serde(default)]
    pub url: Option<String>,
}

/// `PUT /space/audit-webhook` — creates, updates, enables or disables streaming.
pub async fn update_audit_webhook(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<UpdateAuditWebhookRequest>,
) -> Result<Json<AuditWebhookView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let existing = state
        .backend
        .get_audit_webhook(principal.tenant_id, principal.space_id)
        .await?;
    let raw_url = body
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or(existing.endpoint.as_deref())
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_audit_webhook_url",
                "a webhook URL is required when configuring audit streaming",
            )
        })?;
    let endpoint = normalize_audit_webhook_url(raw_url)?;
    let view = state
        .backend
        .update_audit_webhook(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            body.enabled,
            &endpoint,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "audit_webhook.update",
        )
        .await;
    Ok(Json(view))
}

/// `POST /space/audit-webhook/rotate-secret` — replaces the HMAC secret once.
pub async fn rotate_audit_webhook_secret(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<AuditWebhookView>, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let view = state
        .backend
        .rotate_audit_webhook_secret(principal.tenant_id, principal.space_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "audit_webhook.secret.rotate",
        )
        .await;
    Ok(Json(view))
}

/// `POST /space/audit-webhook/test` — queues one synthetic audit event.
pub async fn test_audit_webhook(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let view = state
        .backend
        .get_audit_webhook(principal.tenant_id, principal.space_id)
        .await?;
    if !view.configured || !view.enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "audit_webhook_disabled",
            "configure and enable audit streaming before sending a test event",
        ));
    }
    state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "audit_webhook.test",
        )
        .await?;
    Ok(StatusCode::ACCEPTED)
}

/// One built-in team template.
#[derive(Clone, Debug, serde::Serialize)]
pub struct AgentTemplateView {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub agents: Vec<TemplateAgentView>,
}

/// One agent definition inside a team template.
#[derive(Clone, Debug, serde::Serialize)]
pub struct TemplateAgentView {
    pub name: &'static str,
    pub role: &'static str,
    pub model: &'static str,
    pub system_prompt: &'static str,
    pub tools: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<serde_json::Value>,
}

fn agent_templates() -> Vec<AgentTemplateView> {
    vec![
        AgentTemplateView {
            id: "deep-research",
            name: "Deep Research",
            description: "Plans multiple search angles, reads allowlisted sources and writes a cited research report.",
            agents: vec![TemplateAgentView {
                name: "Deep Researcher",
                role: "lead",
                model: "gpt-5",
                system_prompt: "You are a rigorous research analyst. Break the question into sub-questions, call deep_research to gather multiple perspectives, cross-check dates and disagreements, then write a structured report. Cite every factual claim with [id] matching the deep_research sources and list the cited URLs at the end. State uncertainty and open questions explicitly.",
                tools: vec![
                    "deep_research",
                    "web_search",
                    "web_fetch",
                    "search_knowledge",
                    "spawn_agent",
                    "handoff",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 24,
                    "max_tool_calls": 40,
                    "max_tokens": 120000,
                    "max_wall_time_secs": 1200,
                })),
            }],
        },
        AgentTemplateView {
            id: "writing-editor",
            name: "Writing Editor",
            description: "Edits drafts for clarity, structure and tone while preserving the author's voice.",
            agents: vec![TemplateAgentView {
                name: "Writing Editor",
                role: "expert",
                model: "gpt-4.1",
                system_prompt: "You are a careful editor. Preserve the author's meaning and voice, improve structure and clarity, explain the most important edits briefly, and save substantial rewrites as a canvas artifact.",
                tools: vec!["search_knowledge", "artifact", "skill_load"],
                budget: None,
            }],
        },
        AgentTemplateView {
            id: "data-analyst",
            name: "Data Analyst",
            description: "Explores datasets in the cloud computer, runs Python analysis and reports findings.",
            agents: vec![TemplateAgentView {
                name: "Data Analyst",
                role: "expert",
                model: "gpt-4.1",
                system_prompt: "You are a data analyst. Inspect the attached files first, state assumptions, use Python in the cloud computer for calculations, validate surprising results, and publish generated CSV, spreadsheets, charts or reports with publish_file when the user needs a downloadable file. Save editable notes as canvas artifacts when useful.",
                tools: vec![
                    "computer_exec",
                    "computer_fs",
                    "publish_file",
                    "artifact",
                    "search_knowledge",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 16,
                    "max_tool_calls": 40,
                    "max_tokens": 64000,
                    "max_wall_time_secs": 600,
                })),
            }],
        },
        AgentTemplateView {
            id: "browser-agent",
            name: "Browser Operator",
            description: "Drives the headless browser in the cloud computer to inspect pages, click, type and capture screenshots.",
            agents: vec![TemplateAgentView {
                name: "Browser Operator",
                role: "expert",
                model: "gpt-5",
                system_prompt: "You are a careful browser operator. Use the browser tool to open URLs, inspect the returned element refs before clicking or typing, and take screenshots when visual verification matters. Prefer read-only inspection first; confirm with the user before submitting forms, making purchases or performing other irreversible actions. Report the final URL, key evidence and any blocked step.",
                tools: vec![
                    "browser",
                    "web_search",
                    "web_fetch",
                    "computer_exec",
                    "search_knowledge",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 20,
                    "max_tool_calls": 30,
                    "max_tokens": 80000,
                    "max_wall_time_secs": 900,
                })),
            }],
        },
        AgentTemplateView {
            id: "study-coach",
            name: "Study Coach",
            description: "Guides learning with Socratic questions, active recall, short quizzes and personalized study plans.",
            agents: vec![TemplateAgentView {
                name: "Study Coach",
                role: "expert",
                model: "gpt-4.1",
                system_prompt: "You are an interactive study coach. Diagnose what the learner already knows, break concepts into small steps, ask one focused question at a time, and use active recall and spaced practice. Do not dump the final answer before the learner attempts it unless they explicitly ask. Offer short quizzes or flashcards and save longer study plans or review sheets as canvas artifacts.",
                tools: vec![
                    "search_knowledge",
                    "web_search",
                    "web_fetch",
                    "artifact",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 16,
                    "max_tool_calls": 20,
                    "max_tokens": 64000,
                    "max_wall_time_secs": 600,
                })),
            }],
        },
        AgentTemplateView {
            id: "coding-agent",
            name: "Coding Agent",
            description: "Inspects local or connected GitHub repositories, makes scoped code changes, runs tests, prepares branches and pull requests, and reports verification.",
            agents: vec![TemplateAgentView {
                name: "Coding Agent",
                role: "expert",
                model: "gpt-5",
                system_prompt: "You are a careful coding agent. Inspect the workspace, connected GitHub repositories, issues and existing conventions before editing; make the smallest complete change, run focused tests and checks, and never fabricate command output. Use github_read to understand repository state, github_write to create a feature branch, commit coherent changes (prefer commit_files for multi-file changes) and open a pull request after verification. Never force-push, merge or rewrite shared history without explicit confirmation. Summarize changed files, branch/PR links and verification results; save large design notes or patches as canvas artifacts and publish generated archives or reports with publish_file when useful.",
                tools: vec![
                    "computer_exec",
                    "computer_fs",
                    "publish_file",
                    "browser",
                    "github_read",
                    "github_write",
                    "artifact",
                    "search_knowledge",
                    "spawn_agent",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 24,
                    "max_tool_calls": 40,
                    "max_tokens": 120000,
                    "max_wall_time_secs": 1200,
                })),
            }],
        },
        AgentTemplateView {
            id: "shopping-researcher",
            name: "Shopping Researcher",
            description: "Clarifies needs and budget, compares products and prices across sources, and reports trade-offs with citations.",
            agents: vec![TemplateAgentView {
                name: "Shopping Researcher",
                role: "expert",
                model: "gpt-4.1",
                system_prompt: "You are a careful shopping researcher. Clarify the user's requirements, budget and region before recommending products. Compare candidates on price, specifications, shipping, returns and seller trust using web_search, web_fetch and the browser tool. Prefer primary merchant pages, include currency and retrieval time, cite every factual claim, flag uncertain or stale prices, and never complete a purchase or enter payment details without explicit confirmation.",
                tools: vec![
                    "web_search",
                    "web_fetch",
                    "browser",
                    "artifact",
                    "search_knowledge",
                    "skill_load",
                ],
                budget: Some(serde_json::json!({
                    "max_steps": 20,
                    "max_tool_calls": 30,
                    "max_tokens": 80000,
                    "max_wall_time_secs": 900,
                })),
            }],
        },
        AgentTemplateView {
            id: "research-team",
            name: "Research team",
            description: "A lead delegates research, implementation and review to three specialists.",
            agents: vec![
                TemplateAgentView {
                    name: "team-lead",
                    role: "lead",
                    model: "mock-model",
                    system_prompt: "Plan the task, spawn the researcher, engineer and reviewer in order, then synthesize their results with citations.",
                    tools: vec!["spawn_agent", "handoff", "skill_load", "search_knowledge"],
                    budget: None,
                },
                TemplateAgentView {
                    name: "researcher",
                    role: "expert",
                    model: "mock-model",
                    system_prompt: "Gather evidence from the knowledge base and return concise findings with citations.",
                    tools: vec!["search_knowledge", "skill_load"],
                    budget: None,
                },
                TemplateAgentView {
                    name: "engineer",
                    role: "expert",
                    model: "mock-model",
                    system_prompt: "Implement the requested change in the attached cloud computer and report verification.",
                    tools: vec!["computer_exec", "computer_fs", "skill_load"],
                    budget: None,
                },
                TemplateAgentView {
                    name: "reviewer",
                    role: "expert",
                    model: "mock-model",
                    system_prompt: "Review the result for correctness, security and missing tests, then report concrete findings.",
                    tools: vec!["search_knowledge", "skill_load"],
                    budget: None,
                },
            ],
        },
    ]
}

/// `GET /agent-templates` — built-in lead + expert teams.
pub async fn list_agent_templates(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<AgentTemplateView>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    Ok(Json(agent_templates()))
}

/// `POST /agent-templates/{id}/install`.
pub async fn install_agent_template(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(template_id): Path<String>,
) -> Result<(StatusCode, Json<Vec<AgentView>>), ApiError> {
    authorize(&state, principal, Action::WriteTooling)?;
    let template = agent_templates()
        .into_iter()
        .find(|template| template.id == template_id)
        .ok_or_else(|| ApiError::not_found(format!("agent template {template_id}")))?;
    let default_budget = serde_json::json!({
        "max_steps": 0,
        "max_tokens": 32000,
        "max_wall_time_secs": 300
    });
    let mut installed = Vec::with_capacity(template.agents.len());
    let template_description = template.description.to_owned();
    for agent in template.agents {
        let budget = agent
            .budget
            .clone()
            .unwrap_or_else(|| default_budget.clone());
        let created = state
            .backend
            .create_agent(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                NewAgentInput {
                    role: agent.role.to_owned(),
                    name: agent.name.to_owned(),
                    description: format!("{} · {template_description}", agent.role),
                    system_prompt: agent.system_prompt.to_owned(),
                    model: agent.model.to_owned(),
                    tools: agent.tools.into_iter().map(str::to_owned).collect(),
                    skills: Vec::new(),
                    mcp_server_ids: Vec::new(),
                    budget: Some(budget),
                    conversation_starters: Vec::new(),
                    knowledge_collection_ids: Vec::new(),
                    actions: Vec::new(),
                    visibility: "team".to_owned(),
                },
            )
            .await?;
        installed.push(created);
    }
    state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &format!("agent_template.install:{template_id}"),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(installed)))
}

/// Lowercases a MIME type and drops any parameter (`; charset=utf-8`).
fn normalize_mime(value: &str) -> String {
    value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// Remote computers
// ---------------------------------------------------------------------------

/// Request body for creating or updating an environment profile.
#[derive(Debug, Default, Deserialize)]
pub struct EnvironmentProfileRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub cpu_limit: Option<i32>,
    #[serde(default)]
    pub memory_mb: Option<i32>,
    #[serde(default)]
    pub install_script: Option<String>,
    #[serde(default)]
    pub start_script: Option<String>,
    #[serde(default)]
    pub env_vars: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub required_secrets: Option<Vec<String>>,
    #[serde(default)]
    pub network_secrets: Option<Vec<String>>,
    #[serde(default)]
    pub vpn_secret: Option<String>,
    #[serde(default)]
    pub allowed_hosts: Option<Vec<String>>,
    #[serde(default)]
    pub published: Option<bool>,
    #[serde(default)]
    pub visibility: Option<String>,
}

fn is_runtime_reserved_env_key(upper: &str) -> bool {
    upper.starts_with("LANTING_")
        || matches!(
            upper,
            "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "LD_PRELOAD"
                | "LD_LIBRARY_PATH"
                | "BASH_ENV"
                | "ENV"
        )
}

fn is_valid_environment_key(key: &str) -> bool {
    let mut chars = key.chars();
    key.len() <= 128
        && chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn normalize_secret_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim().to_ascii_uppercase();
    if !is_valid_environment_key(&name) {
        return Err(ApiError::bad_request(
            "invalid_environment_secret",
            "environment secret names must match [A-Za-z_][A-Za-z0-9_]* and be at most 128 characters",
        ));
    }
    if is_runtime_reserved_env_key(&name) {
        return Err(ApiError::bad_request(
            "invalid_environment_secret",
            "environment secrets cannot use reserved runtime names",
        ));
    }
    Ok(name)
}

fn normalize_required_secrets(raw: Vec<String>) -> Result<Vec<String>, ApiError> {
    if raw.len() > 32 {
        return Err(ApiError::bad_request(
            "invalid_environment_secrets",
            "an environment can require at most 32 secrets",
        ));
    }
    let mut normalized = Vec::with_capacity(raw.len());
    for value in raw {
        let name = normalize_secret_name(&value).map_err(|_| {
            ApiError::bad_request(
                "invalid_environment_secrets",
                "required secret names must match [A-Za-z_][A-Za-z0-9_]* and avoid reserved runtime names",
            )
        })?;
        if normalized.contains(&name) {
            return Err(ApiError::bad_request(
                "invalid_environment_secrets",
                "required secret names must be unique",
            ));
        }
        normalized.push(name);
    }
    normalized.sort();
    Ok(normalized)
}

fn normalize_allowed_hosts(raw: Vec<String>) -> Result<Vec<String>, ApiError> {
    if raw.len() > 64 {
        return Err(ApiError::bad_request(
            "invalid_environment_hosts",
            "an environment can allow at most 64 egress host patterns",
        ));
    }
    let mut normalized = Vec::with_capacity(raw.len());
    for value in raw {
        let host = value.trim().trim_end_matches('.').to_ascii_lowercase();
        let domain = host
            .strip_prefix("*.")
            .or_else(|| host.strip_prefix('.'))
            .unwrap_or(&host);
        let valid_domain = !domain.is_empty()
            && domain.len() <= 253
            && domain.parse::<std::net::IpAddr>().is_err()
            && domain != "localhost"
            && !domain.ends_with(".localhost")
            && domain.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '-')
                    && label
                        .chars()
                        .next()
                        .is_some_and(|character| character.is_ascii_alphanumeric())
                    && label
                        .chars()
                        .last()
                        .is_some_and(|character| character.is_ascii_alphanumeric())
            });
        if !valid_domain {
            return Err(ApiError::bad_request(
                "invalid_environment_hosts",
                "allowed hosts must be lowercase domain names or *.domain/.domain patterns without schemes, ports, paths or literal IPs",
            ));
        }
        if !normalized.contains(&host) {
            normalized.push(host);
        }
    }
    normalized.sort();
    Ok(normalized)
}

fn validate_environment_variables(
    variables: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    if variables.len() > 64 {
        return Err(ApiError::bad_request(
            "invalid_environment_variables",
            "environment variables must contain at most 64 entries",
        ));
    }
    for (key, value) in &variables {
        if !is_valid_environment_key(key) {
            return Err(ApiError::bad_request(
                "invalid_environment_variables",
                "environment variable names must match [A-Za-z_][A-Za-z0-9_]* and be at most 128 characters",
            ));
        }
        let upper = key.to_ascii_uppercase();
        let reserved = is_runtime_reserved_env_key(&upper)
            || [
                "SECRET",
                "TOKEN",
                "PASSWORD",
                "PASSWD",
                "CREDENTIAL",
                "PRIVATE_KEY",
                "API_KEY",
                "ACCESS_KEY",
                "AUTHORIZATION",
                "COOKIE",
                "SESSION",
            ]
            .iter()
            .any(|marker| upper.contains(marker));
        if reserved {
            return Err(ApiError::bad_request(
                "invalid_environment_variables",
                "environment variables cannot use reserved runtime names or store secrets; use a credential integration instead",
            ));
        }
        if value.len() > 4_096 || value.contains('\0') {
            return Err(ApiError::bad_request(
                "invalid_environment_variables",
                "environment variable values must be at most 4096 bytes and contain no NUL",
            ));
        }
    }
    Ok(variables)
}

fn normalize_environment_profile(
    body: EnvironmentProfileRequest,
    current: Option<&EnvironmentProfileView>,
) -> Result<EnvironmentProfileInput, ApiError> {
    let name = body
        .name
        .or_else(|| current.map(|profile| profile.name.clone()))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::bad_request("invalid_environment_name", "environment name is required")
        })?;
    if name.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "invalid_environment_name",
            "environment name must be at most 120 characters",
        ));
    }
    let description = body
        .description
        .or_else(|| current.map(|profile| profile.description.clone()))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if description.chars().count() > 2_000 {
        return Err(ApiError::bad_request(
            "invalid_environment_description",
            "environment description must be at most 2000 characters",
        ));
    }
    let image = body
        .image
        .or_else(|| current.map(|profile| profile.image.clone()))
        .unwrap_or_else(|| DEFAULT_IMAGE.to_owned())
        .trim()
        .to_owned();
    if image.is_empty() || image.chars().count() > 500 {
        return Err(ApiError::bad_request(
            "invalid_environment_image",
            "environment image must be between 1 and 500 characters",
        ));
    }
    let cpu_limit = body
        .cpu_limit
        .or_else(|| current.map(|profile| profile.cpu_limit))
        .unwrap_or(DEFAULT_CPU_LIMIT);
    let memory_mb = body
        .memory_mb
        .or_else(|| current.map(|profile| profile.memory_mb))
        .unwrap_or(DEFAULT_MEMORY_MB);
    if !(1..=64).contains(&cpu_limit) || !(256..=262_144).contains(&memory_mb) {
        return Err(ApiError::bad_request(
            "invalid_environment_resources",
            "environment resources must use 1..64 CPUs and 256..262144 MiB memory",
        ));
    }
    let install_script = body
        .install_script
        .or_else(|| current.map(|profile| profile.install_script.clone()))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let start_script = body
        .start_script
        .or_else(|| current.map(|profile| profile.start_script.clone()))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if install_script.chars().count() > 20_000
        || start_script.chars().count() > 10_000
        || install_script.contains('\0')
        || start_script.contains('\0')
    {
        return Err(ApiError::bad_request(
            "invalid_environment_script",
            "environment scripts exceed their size limit or contain NUL",
        ));
    }
    let env_vars = validate_environment_variables(
        body.env_vars
            .or_else(|| current.map(|profile| profile.env_vars.clone()))
            .unwrap_or_default(),
    )?;
    let required_secrets = normalize_required_secrets(
        body.required_secrets
            .or_else(|| current.map(|profile| profile.required_secrets.clone()))
            .unwrap_or_default(),
    )?;
    if required_secrets
        .iter()
        .any(|secret| env_vars.keys().any(|key| key.eq_ignore_ascii_case(secret)))
    {
        return Err(ApiError::bad_request(
            "invalid_environment_secrets",
            "a name cannot be both a plain environment variable and a required secret",
        ));
    }
    let network_secrets = normalize_required_secrets(
        body.network_secrets
            .or_else(|| current.map(|profile| profile.network_secrets.clone()))
            .unwrap_or_default(),
    )
    .map_err(|_| {
        ApiError::bad_request(
            "invalid_environment_secrets",
            "network secret names must match [A-Za-z_][A-Za-z0-9_]* and avoid reserved runtime names",
        )
    })?;
    if network_secrets
        .iter()
        .any(|secret| !required_secrets.contains(secret))
    {
        return Err(ApiError::bad_request(
            "invalid_environment_secrets",
            "network secrets must also be listed in required_secrets",
        ));
    }
    let vpn_secret = match body.vpn_secret {
        Some(raw) => {
            let raw = raw.trim();
            if raw.is_empty() {
                None
            } else {
                Some(normalize_secret_name(raw)?)
            }
        }
        None => current.and_then(|profile| profile.vpn_secret.clone()),
    };
    if let Some(vpn_secret) = &vpn_secret
        && (!required_secrets.contains(vpn_secret) || network_secrets.contains(vpn_secret))
    {
        return Err(ApiError::bad_request(
            "invalid_environment_vpn",
            "vpn_secret must be a required secret and cannot be a network_secret",
        ));
    }
    let allowed_hosts = normalize_allowed_hosts(
        body.allowed_hosts
            .or_else(|| current.map(|profile| profile.allowed_hosts.clone()))
            .unwrap_or_default(),
    )?;
    if vpn_secret.is_some() && allowed_hosts.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_environment_vpn",
            "VPN environments must define at least one allowed host",
        ));
    }
    let visibility = body
        .visibility
        .or_else(|| current.map(|profile| profile.visibility.clone()))
        .unwrap_or_else(|| "private".to_owned())
        .trim()
        .to_ascii_lowercase();
    if !matches!(visibility.as_str(), "private" | "space") {
        return Err(ApiError::bad_request(
            "invalid_environment_visibility",
            "environment visibility must be private or space",
        ));
    }
    let published = body
        .published
        .or_else(|| current.map(|profile| profile.published))
        .unwrap_or(false);
    if published && visibility != "space" {
        return Err(ApiError::bad_request(
            "invalid_environment_visibility",
            "published environments must be visible to the space",
        ));
    }
    Ok(EnvironmentProfileInput {
        name,
        description,
        image,
        cpu_limit,
        memory_mb,
        install_script,
        start_script,
        env_vars,
        required_secrets,
        network_secrets,
        vpn_secret,
        allowed_hosts,
        published,
        visibility,
    })
}

fn can_read_environment_profile(
    profile: &EnvironmentProfileView,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> bool {
    profile.space_id == space_id
        && (matches!(role, Role::Owner | Role::Admin)
            || profile.created_by_user_id == Some(user_id)
            || (profile.published && profile.visibility == "space"))
}

fn can_edit_environment_profile(
    profile: &EnvironmentProfileView,
    space_id: SpaceId,
    user_id: UserId,
    role: Role,
) -> bool {
    profile.space_id == space_id
        && (matches!(role, Role::Owner | Role::Admin)
            || profile.created_by_user_id == Some(user_id))
}

/// `GET /environments` — lists environment profiles visible to the caller.
pub async fn list_environment_profiles(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<EnvironmentProfileView>>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;
    let mut profiles = state
        .backend
        .list_environment_profiles(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            matches!(principal.role, Role::Owner | Role::Admin),
        )
        .await?;
    for profile in &mut profiles {
        profile.can_edit = can_edit_environment_profile(
            profile,
            principal.space_id,
            principal.user_id,
            principal.role,
        );
    }
    Ok(Json(profiles))
}

/// `POST /environments` — creates one reusable environment profile.
pub async fn create_environment_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<EnvironmentProfileRequest>,
) -> Result<(StatusCode, Json<EnvironmentProfileView>), ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    let input = normalize_environment_profile(body, None)?;
    let mut profile = state
        .backend
        .create_environment_profile(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            input,
        )
        .await?;
    profile.can_edit = true;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "environment.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(profile)))
}

/// `GET /environments/{id}` — loads one visible environment profile.
pub async fn get_environment_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<EnvironmentProfileView>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;
    let mut profile = state
        .backend
        .get_environment_profile(principal.tenant_id, principal.space_id, id)
        .await?;
    if !can_read_environment_profile(
        &profile,
        principal.space_id,
        principal.user_id,
        principal.role,
    ) {
        return Err(ApiError::not_found("Environment profile not found"));
    }
    profile.can_edit = can_edit_environment_profile(
        &profile,
        principal.space_id,
        principal.user_id,
        principal.role,
    );
    Ok(Json(profile))
}

/// `PATCH /environments/{id}` — updates one environment profile.
pub async fn update_environment_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<EnvironmentProfileRequest>,
) -> Result<Json<EnvironmentProfileView>, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    let current = state
        .backend
        .get_environment_profile(principal.tenant_id, principal.space_id, id)
        .await?;
    if !can_edit_environment_profile(
        &current,
        principal.space_id,
        principal.user_id,
        principal.role,
    ) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only the creator or a workspace admin can edit this environment",
        ));
    }
    let input = normalize_environment_profile(body, Some(&current))?;
    let mut profile = state
        .backend
        .update_environment_profile(principal.tenant_id, principal.space_id, id, input)
        .await?;
    profile.can_edit = true;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            if profile.published != current.published {
                if profile.published {
                    "environment.publish"
                } else {
                    "environment.unpublish"
                }
            } else {
                "environment.update"
            },
        )
        .await;
    Ok(Json(profile))
}

/// `DELETE /environments/{id}` — deletes one environment profile.
pub async fn delete_environment_profile(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    let current = state
        .backend
        .get_environment_profile(principal.tenant_id, principal.space_id, id)
        .await?;
    if !can_edit_environment_profile(
        &current,
        principal.space_id,
        principal.user_id,
        principal.role,
    ) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only the creator or a workspace admin can delete this environment",
        ));
    }
    state
        .backend
        .delete_environment_profile(principal.tenant_id, principal.space_id, id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "environment.delete",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body for writing one personal environment secret.
#[derive(Debug, Deserialize)]
pub struct EnvironmentSecretRequest {
    pub value: String,
}

/// `GET /me/environment-secrets` — lists the caller's secret names only.
pub async fn list_environment_secrets(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<EnvironmentSecretView>>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;
    Ok(Json(
        state
            .backend
            .list_environment_secrets(principal.tenant_id, principal.space_id, principal.user_id)
            .await?,
    ))
}

/// `PUT /me/environment-secrets/{name}` — seals or replaces one secret.
pub async fn upsert_environment_secret(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(name): Path<String>,
    Json(body): Json<EnvironmentSecretRequest>,
) -> Result<Json<EnvironmentSecretView>, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    if !state.backend.byok_enabled() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "secret_vault_disabled",
            "environment secrets are disabled: LANTING_MASTER_KEY is not configured",
        ));
    }
    let name = normalize_secret_name(&name)?;
    if body.value.is_empty() || body.value.len() > 16_384 || body.value.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_environment_secret",
            "environment secret values must be 1..16384 bytes and contain no NUL",
        ));
    }
    let secret = state
        .backend
        .upsert_environment_secret(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &name,
            &body.value,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "environment_secret.set",
        )
        .await;
    Ok(Json(secret))
}

/// `DELETE /me/environment-secrets/{name}` — removes one personal secret.
pub async fn delete_environment_secret(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    let name = normalize_secret_name(&name)?;
    state
        .backend
        .delete_environment_secret(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            &name,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "environment_secret.delete",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Request body for resolving brokered network credentials.
#[derive(Debug, Deserialize)]
pub struct EgressCredentialBrokerRequest {
    pub token: String,
}

#[derive(Debug, Deserialize)]
struct EgressCredentialClaims {
    v: u8,
    tenant_id: TenantId,
    computer_id: ComputerId,
    #[serde(default)]
    network_secrets: Vec<String>,
}

/// Plaintext values returned only to the authenticated egress proxy.
#[derive(Debug, Serialize)]
pub struct EgressCredentialBrokerView {
    pub values: BTreeMap<String, String>,
}

fn verify_egress_policy_token(
    token: &str,
    secret: &[u8],
) -> Result<EgressCredentialClaims, ApiError> {
    let invalid = || {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_egress_policy",
            "egress policy token is invalid",
        )
    };
    let (payload_text, signature_text) = token.split_once('.').ok_or_else(invalid)?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload_text)
        .map_err(|_| invalid())?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature_text)
        .map_err(|_| invalid())?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).map_err(|_| invalid())?;
    mac.update(&payload);
    mac.verify_slice(&signature).map_err(|_| invalid())?;
    let claims: EgressCredentialClaims = serde_json::from_slice(&payload).map_err(|_| invalid())?;
    if claims.v != 1 || claims.network_secrets.len() > 32 {
        return Err(invalid());
    }
    Ok(claims)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

fn broker_authorized(headers: &HeaderMap, secret: &[u8]) -> bool {
    let Some(value) = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(token) = value.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(token.as_bytes(), secret)
}

/// `POST /internal/egress/credentials` — resolves network-only secrets for a
/// signed computer policy. The endpoint requires both the proxy-only bearer
/// secret and the HMAC policy token and is exempt from user authentication.
pub async fn egress_credentials(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<EgressCredentialBrokerRequest>,
) -> Result<
    (
        [(axum::http::HeaderName, &'static str); 1],
        Json<EgressCredentialBrokerView>,
    ),
    ApiError,
> {
    let secret = state
        .egress_policy_secret
        .as_deref()
        .filter(|value| value.len() >= MIN_EGRESS_POLICY_SECRET_BYTES)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "egress_broker_disabled",
                "network credential broker is disabled: LANTING_EGRESS_POLICY_SECRET is not configured",
            )
        })?;
    if !broker_authorized(&headers, secret) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_broker_credentials",
            "egress broker credentials are invalid",
        ));
    }
    let claims = verify_egress_policy_token(&body.token, secret)?;
    let values = state
        .backend
        .resolve_computer_network_secrets(
            claims.tenant_id,
            claims.computer_id,
            &claims.network_secrets,
        )
        .await?;
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(EgressCredentialBrokerView { values }),
    ))
}

/// `GET /computers` — the live computers of the caller's space.
pub async fn list_computers(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ComputerView>>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;

    let computers = state
        .backend
        .list_computers(principal.tenant_id, principal.space_id)
        .await?;

    Ok(Json(computers))
}

/// Request body of `POST /computers`; every field is optional.
#[derive(Debug, Default, Deserialize)]
pub struct CreateComputerRequest {
    /// Human readable name.
    #[serde(default)]
    pub name: Option<String>,
    /// Container image.
    #[serde(default)]
    pub image: Option<String>,
    /// CPU limit in whole cores.
    #[serde(default)]
    pub cpu_limit: Option<i32>,
    /// Memory limit in MiB.
    #[serde(default)]
    pub memory_mb: Option<i32>,
    /// Optional reusable environment profile to apply.
    #[serde(default)]
    pub environment_id: Option<Uuid>,
}

/// `POST /computers` — creates a computer in the caller's space.
///
/// A space that already has `LANTING_MAX_COMPUTERS_PER_SPACE` live computers
/// answers `409 computer_quota_exceeded`.
pub async fn create_computer(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateComputerRequest>,
) -> Result<(StatusCode, Json<ComputerView>), ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;

    let profile = match body.environment_id {
        Some(environment_id) => {
            let profile = state
                .backend
                .get_environment_profile(principal.tenant_id, principal.space_id, environment_id)
                .await?;
            if !can_read_environment_profile(
                &profile,
                principal.space_id,
                principal.user_id,
                principal.role,
            ) {
                return Err(ApiError::not_found("Environment profile not found"));
            }
            Some(profile)
        }
        None => None,
    };
    let name = normalize_optional(body.name)
        .or_else(|| profile.as_ref().map(|profile| profile.name.clone()))
        .unwrap_or_else(|| DEFAULT_NAME.to_owned());
    let image = normalize_optional(body.image)
        .or_else(|| profile.as_ref().map(|profile| profile.image.clone()))
        .unwrap_or_else(|| DEFAULT_IMAGE.to_owned());
    let cpu_limit = body
        .cpu_limit
        .or_else(|| profile.as_ref().map(|profile| profile.cpu_limit))
        .unwrap_or(DEFAULT_CPU_LIMIT);
    let memory_mb = body
        .memory_mb
        .or_else(|| profile.as_ref().map(|profile| profile.memory_mb))
        .unwrap_or(DEFAULT_MEMORY_MB);
    let mut env_vars = profile
        .as_ref()
        .map(|profile| profile.env_vars.clone())
        .unwrap_or_default();
    let allowed_hosts = profile
        .as_ref()
        .map(|profile| profile.allowed_hosts.clone())
        .unwrap_or_default();
    let network_secrets = profile
        .as_ref()
        .map(|profile| profile.network_secrets.clone())
        .unwrap_or_default();
    let mut vpn_config = None;
    if let Some(profile) = &profile
        && !profile.required_secrets.is_empty()
    {
        if !state.backend.byok_enabled() {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "secret_vault_disabled",
                "environment secrets are disabled: LANTING_MASTER_KEY is not configured",
            ));
        }
        let resolved = state
            .backend
            .resolve_environment_secrets(
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                &profile.required_secrets,
            )
            .await?;
        let missing = profile
            .required_secrets
            .iter()
            .filter(|name| !resolved.contains_key(*name))
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "missing_environment_secrets",
                format!(
                    "missing personal environment secrets: {}",
                    missing.join(", ")
                ),
            ));
        }
        vpn_config = profile
            .vpn_secret
            .as_ref()
            .and_then(|name| resolved.get(name).cloned());
        for (name, value) in resolved {
            if !network_secrets.contains(&name)
                && profile.vpn_secret.as_deref() != Some(name.as_str())
            {
                env_vars.insert(name, value);
            }
        }
    }

    let computer = state
        .backend
        .create_computer(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            CreateComputer {
                name,
                image,
                cpu_limit,
                memory_mb,
                env_vars,
                allowed_hosts,
                network_secrets,
                vpn_config,
            },
        )
        .await?;

    if let Some(profile) = profile
        && let Err(detail) = run_environment_setup(
            &state,
            principal,
            computer.id,
            &profile.install_script,
            &profile.start_script,
        )
        .await
    {
        let _ = state
            .backend
            .delete_computer(principal.tenant_id, computer.id)
            .await;
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "environment_setup_failed",
            detail,
        ));
    }

    Ok((StatusCode::CREATED, Json(computer)))
}

async fn run_environment_setup(
    state: &AppState,
    principal: Principal,
    computer_id: ComputerId,
    install_script: &str,
    start_script: &str,
) -> Result<(), String> {
    ensure_live_computer(state, principal, computer_id)
        .await
        .map_err(|error| error.message)?;
    for (label, script) in [
        ("install", install_script.trim()),
        ("start", start_script.trim()),
    ] {
        if script.is_empty() {
            continue;
        }
        let result = state
            .computer_ops
            .exec(
                computer_id,
                ExecRequest {
                    command: script.to_owned(),
                    cwd: None,
                    timeout_ms: Some(600_000),
                    stdin: None,
                },
            )
            .await
            .map_err(|error| format!("{label} script failed to start: {error}"))?;
        if result.exit_code != Some(0) {
            let stderr = result.stderr.trim().chars().take(500).collect::<String>();
            return Err(format!(
                "{label} script exited with {:?}: {stderr}",
                result.exit_code
            ));
        }
    }
    Ok(())
}

/// `GET /computers/{id}` — one computer of the caller's tenant.
pub async fn get_computer(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
) -> Result<Json<ComputerView>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;

    let computer = state
        .backend
        .get_computer(principal.tenant_id, computer_id)
        .await?;

    Ok(Json(computer))
}

/// `DELETE /computers/{id}` — deletes a computer; idempotent.
pub async fn delete_computer(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;

    state
        .backend
        .delete_computer(principal.tenant_id, computer_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Query string of `GET /computers/{id}/terminal`.
#[derive(Debug, Default, Deserialize)]
pub struct TerminalQuery {
    /// Bearer token for clients that cannot set an `Authorization` header
    /// (browsers opening a WebSocket).
    #[serde(default)]
    pub token: Option<String>,
    /// Active workspace space for token-query WebSocket clients.
    #[serde(default)]
    pub space: Option<lanting_types::SpaceId>,
}

/// `GET /computers/{id}/terminal` — upgrades to a WebSocket proxying the
/// `computerd` frame protocol.
///
/// Authentication accepts either `Authorization: Bearer <token>` or
/// `?token=<token>`. The computer is loaded inside the caller's tenant before
/// the upgrade, so a computer of another tenant (or a destroyed one) is a
/// plain 404 instead of an empty stream.
pub async fn computer_terminal(
    State(state): State<AppState>,
    Path(computer_id): Path<ComputerId>,
    Query(query): Query<TerminalQuery>,
    headers: HeaderMap,
    // Taken as a `Result` so authentication and the tenant check run before
    // the upgrade rejection: a bad token or a foreign computer is a 401/403/404
    // rather than a generic "upgrade required".
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let authorization = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            query
                .token
                .as_deref()
                .map(|token| format!("Bearer {token}"))
        });

    let principal = state
        .auth
        .authenticate_with_space(authorization.as_deref(), query.space)
        .await
        .map_err(|err| match err {
            AuthError::Misconfigured => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
            ),
            AuthError::MissingToken | AuthError::InvalidToken => {
                ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", err.to_string())
            }
            AuthError::ProviderUnavailable => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "auth_unavailable",
                err.to_string(),
            ),
            AuthError::MembershipRequired | AuthError::Forbidden => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
            AuthError::PasswordChangeRequired | AuthError::SetupRequired => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
        })?;

    authorize(&state, principal, Action::WriteComputer)?;

    let computer = state
        .backend
        .get_computer(principal.tenant_id, computer_id)
        .await?;
    if computer.state == ComputerState::Destroyed {
        return Err(ApiError::not_found(format!(
            "computer {computer_id} is destroyed"
        )));
    }

    let ws = ws.map_err(|rejection| {
        let status = rejection.status();
        ApiError::new(status, "upgrade_required", rejection.body_text())
    })?;

    let connector = state.terminal.clone();
    Ok(ws
        .on_upgrade(move |socket| crate::terminal::proxy(socket, connector, computer_id))
        .into_response())
}

/// `GET /computers/{id}/stream` — authenticated WebSocket proxy to the optional
/// Selkies desktop-stream sidecar.
pub async fn computer_stream(
    State(state): State<AppState>,
    Path(computer_id): Path<ComputerId>,
    Query(query): Query<TerminalQuery>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let authorization = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            query
                .token
                .as_deref()
                .map(|token| format!("Bearer {token}"))
        });
    let principal = state
        .auth
        .authenticate_with_space(authorization.as_deref(), query.space)
        .await
        .map_err(|err| match err {
            AuthError::Misconfigured => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                err.to_string(),
            ),
            AuthError::MissingToken | AuthError::InvalidToken => {
                ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", err.to_string())
            }
            AuthError::ProviderUnavailable => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "auth_unavailable",
                err.to_string(),
            ),
            AuthError::MembershipRequired | AuthError::Forbidden => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
            AuthError::PasswordChangeRequired | AuthError::SetupRequired => {
                ApiError::new(StatusCode::FORBIDDEN, "forbidden", err.to_string())
            }
        })?;
    authorize(&state, principal, Action::ReadComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    let ws = ws.map_err(|rejection| {
        let status = rejection.status();
        ApiError::new(status, "upgrade_required", rejection.body_text())
    })?;
    let connector = state.stream.clone();
    Ok(ws
        .on_upgrade(move |socket| crate::terminal::proxy(socket, connector, computer_id))
        .into_response())
}

/// `GET /computers/{id}/desktop` — shared WebCodecs/JPEG playback page used
/// directly by the web client and through NSH `WebView` on desktop/mobile.
pub async fn computer_desktop_page(
    State(state): State<AppState>,
    Path(computer_id): Path<ComputerId>,
    Query(query): Query<TerminalQuery>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let authorization = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            query
                .token
                .as_deref()
                .map(|token| format!("Bearer {token}"))
        });
    let principal = match state.auth.authenticate(authorization.as_deref()).await {
        Ok(principal) => principal,
        Err(_) => {
            let token = authorization
                .as_deref()
                .and_then(|value| {
                    value
                        .strip_prefix("Bearer ")
                        .or_else(|| value.strip_prefix("bearer "))
                })
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::UNAUTHORIZED,
                        "unauthorized",
                        "missing bearer token",
                    )
                })?;
            state
                .backend
                .authenticate_pat(token)
                .await?
                .ok_or_else(|| {
                    ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "invalid PAT")
                })?
        }
    };
    authorize(&state, principal, Action::ReadComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    let html = DESKTOP_PLAYER_HTML.replace("__COMPUTER_ID__", &computer_id.to_string());
    Ok((
        [
            (
                axum::http::header::CACHE_CONTROL,
                "no-store, max-age=0".to_owned(),
            ),
            (
                axum::http::header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; img-src data: blob:; media-src blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self' ws: wss:".to_owned(),
            ),
        ],
        Html(html),
    ))
}

const DESKTOP_PLAYER_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
html,body{margin:0;width:100%;height:100%;background:#0b0f14;color:#dbe4ee;font:13px system-ui,sans-serif;overflow:hidden}
#stage{width:100%;height:100%;display:flex;align-items:center;justify-content:center}
canvas,img{max-width:100%;max-height:100%;object-fit:contain;background:#000}
#status{position:fixed;left:8px;bottom:8px;padding:4px 8px;border-radius:6px;background:#000a;color:#9fb3c8}
</style>
</head>
<body>
<div id="stage"><canvas id="video" hidden></canvas><img id="fallback" alt=""></div>
<div id="status">connecting</div>
<script>
(() => {
  const computerId = "__COMPUTER_ID__";
  const params = new URLSearchParams(location.search);
  const token = params.get("token") || "";
  const wsScheme = location.protocol === "https:" ? "wss:" : "ws:";
  const wsUrl = `${wsScheme}//${location.host}/computers/${computerId}/stream?token=${encodeURIComponent(token)}`;
  const mode = "VideoDecoder" in globalThis ? "webcodecs" : "jpeg";
  const status = document.getElementById("status");
  const canvas = document.getElementById("video");
  const fallback = document.getElementById("fallback");
  const ctx = canvas.getContext("2d");
  let decoder = null;
  let configured = false;
  const ws = new WebSocket(wsUrl);
  ws.binaryType = "arraybuffer";
  const showStatus = (text) => { status.textContent = `${mode} · ${text}`; };
  const showJpeg = (bytes) => {
    const blob = new Blob([bytes], { type: "image/jpeg" });
    const url = URL.createObjectURL(blob);
    fallback.onload = () => URL.revokeObjectURL(url);
    fallback.src = url;
    fallback.hidden = false;
    canvas.hidden = true;
  };
  if (mode === "webcodecs") {
    decoder = new VideoDecoder({
      output(frame) {
        if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
          canvas.width = frame.displayWidth;
          canvas.height = frame.displayHeight;
        }
        ctx.drawImage(frame, 0, 0);
        frame.close();
        canvas.hidden = false;
        fallback.hidden = true;
      },
      error(error) { showStatus(`decoder error: ${error.message || error}`); },
    });
  }
  ws.onopen = () => {
    ws.send(JSON.stringify({ type: "mode", mode }));
    showStatus("connected");
  };
  ws.onclose = () => showStatus("closed");
  ws.onerror = () => showStatus("connection error");
  ws.onmessage = async (event) => {
    if (typeof event.data === "string") {
      try {
        const message = JSON.parse(event.data);
        if (message.type === "jpeg" && typeof message.data === "string") {
          fallback.src = message.data.startsWith("data:") ? message.data : `data:image/jpeg;base64,${message.data}`;
          fallback.hidden = false;
          canvas.hidden = true;
          showStatus("frame");
        }
      } catch { showStatus("invalid control frame"); }
      return;
    }
    const bytes = new Uint8Array(event.data);
    if (bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xd8) {
      showJpeg(bytes);
      showStatus("frame");
      return;
    }
    if (mode !== "webcodecs" || !decoder || bytes.length < 2) return;
    const kind = bytes[0];
    if (kind === 0 && !configured) {
      decoder.configure({
        codec: "avc1.42E01E",
        codedWidth: 1280,
        codedHeight: 800,
        optimizeForLatency: true,
        description: bytes.slice(1),
      });
      configured = true;
      return;
    }
    if (kind === 1 && configured) {
      decoder.decode(new EncodedVideoChunk({
        type: bytes[1] === 1 ? "key" : "delta",
        timestamp: performance.now() * 1000,
        data: bytes.slice(2),
      }));
    }
  };
})();
</script>
</body>
</html>"#;

fn map_computer_ops_error(err: crate::computer_ops::ComputerOpsError) -> ApiError {
    ApiError::new(
        StatusCode::from_u16(err.status).unwrap_or(StatusCode::BAD_GATEWAY),
        err.code,
        err.message,
    )
}

async fn ensure_live_computer(
    state: &AppState,
    principal: Principal,
    computer_id: ComputerId,
) -> Result<(), ApiError> {
    let computer = state
        .backend
        .get_computer(principal.tenant_id, computer_id)
        .await?;
    if computer.state == ComputerState::Destroyed {
        return Err(ApiError::not_found(format!(
            "computer {computer_id} is destroyed"
        )));
    }
    Ok(())
}

/// `POST /computers/{id}/exec` — runs a command inside a live computer.
pub async fn computer_exec(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
    Json(request): Json<ExecRequest>,
) -> Result<Json<ExecResponse>, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    state
        .computer_ops
        .exec(computer_id, request)
        .await
        .map(Json)
        .map_err(map_computer_ops_error)
}

/// `POST /computers/{id}/browser` — controls the computer's headless browser.
pub async fn computer_browser(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
    Json(request): Json<BrowserRequest>,
) -> Result<Json<BrowserResponse>, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    state
        .computer_ops
        .browser(computer_id, request)
        .await
        .map(Json)
        .map_err(map_computer_ops_error)
}

/// Query string of the computer filesystem endpoints.
#[derive(Debug, Default, Deserialize)]
pub struct ComputerFsQuery {
    /// Workspace-relative path; defaults to the root.
    #[serde(default)]
    pub path: String,
}

/// `GET /computers/{id}/fs` — lists a directory.
pub async fn computer_fs_list(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
    Query(query): Query<ComputerFsQuery>,
) -> Result<Json<FsListing>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    let path = if query.path.trim().is_empty() {
        "."
    } else {
        query.path.trim()
    };
    state
        .computer_ops
        .list(computer_id, path)
        .await
        .map(Json)
        .map_err(map_computer_ops_error)
}

/// `GET /computers/{id}/fs/read` — reads a file.
pub async fn computer_fs_read(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
    Query(query): Query<ComputerFsQuery>,
) -> Result<Json<FsContent>, ApiError> {
    authorize(&state, principal, Action::ReadComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    state
        .computer_ops
        .read(computer_id, query.path.trim())
        .await
        .map(Json)
        .map_err(map_computer_ops_error)
}

/// `PUT /computers/{id}/fs/write` — writes a file.
pub async fn computer_fs_write(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(computer_id): Path<ComputerId>,
    Json(request): Json<FsWriteRequest>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteComputer)?;
    ensure_live_computer(&state, principal, computer_id).await?;
    state
        .computer_ops
        .write(computer_id, request)
        .await
        .map_err(map_computer_ops_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api-keys` — PAT metadata without plaintext tokens.
pub async fn list_api_keys(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<PatView>>, ApiError> {
    authorize(&state, principal, Action::ReadCredential)?;
    Ok(Json(
        state
            .backend
            .list_pats(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `POST /api-keys`.
#[derive(Debug, Deserialize)]
pub struct CreateApiKeyRequest {
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// `POST /api-keys` — creates a PAT and returns its plaintext once.
pub async fn create_api_key(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateApiKeyRequest>,
) -> Result<(StatusCode, Json<PatView>), ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("empty_name", "PAT name is empty"));
    }
    let token = state
        .backend
        .create_pat(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            principal.role,
            name,
            body.scopes,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(token)))
}

/// `DELETE /api-keys/{id}` — revokes a PAT.
pub async fn delete_api_key(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    state.backend.revoke_pat(principal.tenant_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /service-accounts` — lists non-human workspace identities.
pub async fn list_service_accounts(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ServiceAccountView>>, ApiError> {
    authorize(&state, principal, Action::ReadCredential)?;
    Ok(Json(
        state
            .backend
            .list_service_accounts(principal.tenant_id, principal.space_id)
            .await?,
    ))
}

/// Request body of `POST /service-accounts`.
#[derive(Debug, Deserialize)]
pub struct CreateServiceAccountRequest {
    pub name: String,
    #[serde(default = "default_service_account_role")]
    pub role: String,
}

fn default_service_account_role() -> String {
    "member".to_owned()
}

/// `POST /service-accounts` — creates one service account.
pub async fn create_service_account(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateServiceAccountRequest>,
) -> Result<(StatusCode, Json<ServiceAccountView>), ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "invalid_service_account_name",
            "service account name must be between 1 and 120 characters",
        ));
    }
    let role = body.role.trim().parse::<Role>().map_err(|_| {
        ApiError::bad_request(
            "invalid_service_account_role",
            "service account role must be owner, admin, member or viewer",
        )
    })?;
    let account = state
        .backend
        .create_service_account(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            name,
            role,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "service_account.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(account)))
}

/// `GET /service-accounts/{id}` — loads one service account.
pub async fn get_service_account(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<ServiceAccountView>, ApiError> {
    authorize(&state, principal, Action::ReadCredential)?;
    Ok(Json(
        state
            .backend
            .get_service_account(principal.tenant_id, id)
            .await?,
    ))
}

/// Request body of `PATCH /service-accounts/{id}`.
#[derive(Debug, Deserialize)]
pub struct SetServiceAccountEnabledRequest {
    pub enabled: bool,
}

/// `PATCH /service-accounts/{id}` — enables or disables one service account.
pub async fn set_service_account_enabled(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<SetServiceAccountEnabledRequest>,
) -> Result<Json<ServiceAccountView>, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let account = state
        .backend
        .set_service_account_enabled(principal.tenant_id, id, body.enabled)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            if body.enabled {
                "service_account.enable"
            } else {
                "service_account.disable"
            },
        )
        .await;
    Ok(Json(account))
}

/// `DELETE /service-accounts/{id}` — deletes one service account.
pub async fn delete_service_account(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    state
        .backend
        .delete_service_account(principal.tenant_id, id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "service_account.delete",
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /service-accounts/{id}/tokens` — lists token metadata.
pub async fn list_service_account_tokens(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<ServiceAccountTokenView>>, ApiError> {
    authorize(&state, principal, Action::ReadCredential)?;
    Ok(Json(
        state
            .backend
            .list_service_account_tokens(principal.tenant_id, principal.space_id, id)
            .await?,
    ))
}

/// Request body of `POST /service-accounts/{id}/tokens`.
#[derive(Debug, Deserialize)]
pub struct CreateServiceAccountTokenRequest {
    pub name: String,
    #[serde(default = "default_service_account_scopes")]
    pub scopes: Vec<String>,
    #[serde(default = "default_service_account_ttl")]
    pub ttl: i64,
}

fn default_service_account_scopes() -> Vec<String> {
    vec!["codex".to_owned()]
}

fn default_service_account_ttl() -> i64 {
    30 * 24 * 60 * 60
}

/// `POST /service-accounts/{id}/tokens` — creates one expiring token.
pub async fn create_service_account_token(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateServiceAccountTokenRequest>,
) -> Result<(StatusCode, Json<ServiceAccountTokenView>), ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "invalid_service_account_token_name",
            "service account token name must be between 1 and 120 characters",
        ));
    }
    if !(1..=31_536_000).contains(&body.ttl) {
        return Err(ApiError::bad_request(
            "invalid_service_account_token_ttl",
            "ttl must be between 1 second and 365 days",
        ));
    }
    let mut scopes = Vec::new();
    for scope in body.scopes {
        let scope = scope.trim();
        if scope.is_empty() || scope.chars().count() > 120 {
            return Err(ApiError::bad_request(
                "invalid_service_account_scopes",
                "service account token scopes must be between 1 and 120 characters",
            ));
        }
        if !scopes.iter().any(|existing| existing == scope) {
            scopes.push(scope.to_owned());
        }
    }
    if scopes.is_empty() || scopes.len() > 16 {
        return Err(ApiError::bad_request(
            "invalid_service_account_scopes",
            "service account tokens require between 1 and 16 scopes",
        ));
    }
    if !scopes.iter().any(|scope| scope == "codex") {
        return Err(ApiError::bad_request(
            "invalid_service_account_scopes",
            "service account tokens must include the codex scope",
        ));
    }
    let expires_at = Utc::now() + Duration::seconds(body.ttl);
    let token = state
        .backend
        .create_service_account_token(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            id,
            name,
            scopes,
            expires_at,
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "service_account.token.create",
        )
        .await;
    Ok((StatusCode::CREATED, Json(token)))
}

/// `DELETE /service-accounts/{id}/tokens/{token_id}` — revokes one token.
pub async fn revoke_service_account_token(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((id, token_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<ServiceAccountTokenView>, ApiError> {
    authorize(&state, principal, Action::WriteCredential)?;
    let token = state
        .backend
        .revoke_service_account_token(principal.tenant_id, principal.space_id, id, token_id)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "service_account.token.revoke",
        )
        .await;
    Ok(Json(token))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Refuses the request unless the caller's role may perform `action`.
pub(crate) fn authorize(
    state: &AppState,
    principal: Principal,
    action: Action,
) -> Result<(), ApiError> {
    if lanting_authz::can(principal.role, action) {
        let result = state
            .rate_limiter
            .check(principal.user_id)
            .map_err(|retry_after| {
                ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate_limited",
                    format!(
                        "rate limit exceeded; retry after {:.2}s",
                        retry_after.as_secs_f64()
                    ),
                )
            });
        if result.is_ok() {
            let backend = state.backend.clone();
            let action = action.as_str().to_owned();
            tokio::spawn(async move {
                let _ = backend
                    .record_audit(
                        principal.tenant_id,
                        principal.space_id,
                        principal.user_id,
                        &action,
                    )
                    .await;
            });
        }
        result
    } else {
        Err(ApiError::forbidden(principal.role, action))
    }
}

fn normalize_audit_webhook_url(raw: &str) -> Result<String, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().count() > 2048 {
        return Err(ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must be 1..=2048 characters",
        ));
    }
    let parsed = url::Url::parse(raw).map_err(|_| {
        ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must be an absolute URL",
        )
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must use http or https",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must not contain credentials",
        ));
    }
    if parsed.fragment().is_some() {
        return Err(ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must not contain a fragment",
        ));
    }
    let host = parsed.host_str().ok_or_else(|| {
        ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must include a hostname",
        )
    })?;
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if parsed.scheme() == "http" && !loopback {
        return Err(ApiError::bad_request(
            "invalid_audit_webhook_url",
            "audit webhook URL must use https outside loopback",
        ));
    }
    Ok(parsed.to_string())
}

/// Deserialises an optional field into `Option<Option<T>>`, so `null` becomes
/// `Some(None)` while a missing field stays `None` (thanks to
/// `#[serde(default)]`).
fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Trims an optional string and turns the empty result into `None`.
fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod attachment_tests {
    use async_trait::async_trait;

    use super::*;
    use crate::video::{ExtractedAudio, ProcessedVideo, VideoError, VideoProcessor};
    use lanting_types::UserId;

    struct FixedVideoProcessor;

    #[async_trait]
    impl VideoProcessor for FixedVideoProcessor {
        async fn process(&self, _mime: &str, _bytes: &[u8]) -> Result<ProcessedVideo, VideoError> {
            Ok(ProcessedVideo {
                duration_seconds: Some(12.5),
                width: Some(640),
                height: Some(360),
                frames: vec![
                    "data:image/jpeg;base64,AAAA".to_owned(),
                    "data:image/jpeg;base64,BBBB".to_owned(),
                ],
                audio: Some(ExtractedAudio {
                    mime: "audio/mpeg".to_owned(),
                    bytes: vec![1, 2, 3, 4],
                }),
            })
        }
    }

    struct UnavailableVideoProcessor;

    #[async_trait]
    impl VideoProcessor for UnavailableVideoProcessor {
        async fn process(&self, _mime: &str, _bytes: &[u8]) -> Result<ProcessedVideo, VideoError> {
            Err(VideoError::Unavailable(
                "ffmpeg is not installed".to_owned(),
            ))
        }
    }

    fn test_state_and_principal() -> (AppState, Principal) {
        let state = AppState::new(
            std::sync::Arc::new(crate::tests::MockBackend::default()),
            crate::tests::auth_state(Role::Owner),
            None,
            std::sync::Arc::new(lanting_agent::CancelRegistry::memory()),
        );
        let principal = Principal {
            tenant_id: lanting_types::TenantId::new(Uuid::from_u128(0x0a)),
            space_id: SpaceId::new(Uuid::from_u128(0x0b)),
            user_id: UserId::new(Uuid::from_u128(0x0e)),
            role: Role::Owner,
        };
        (state, principal)
    }

    #[tokio::test]
    async fn document_attachments_are_extracted_into_model_context() {
        let (state, principal) = test_state_and_principal();
        let data = base64::engine::general_purpose::STANDARD.encode("<h1>Hello PDF</h1>");
        let parts = build_run_parts(
            &state,
            principal,
            "summarize",
            vec![RunAttachmentInput::Document {
                name: "report.html".to_owned(),
                mime: "text/html".to_owned(),
                data_base64: data,
            }],
        )
        .await
        .unwrap();
        assert!(matches!(
            &parts[1],
            Part::Attachment { name, mime, text }
                if name == "report.html" && mime == "text/html" && text.contains("Hello PDF")
        ));
    }

    #[tokio::test]
    async fn invalid_document_base64_is_rejected() {
        let (state, principal) = test_state_and_principal();
        let error = build_run_parts(
            &state,
            principal,
            "summarize",
            vec![RunAttachmentInput::Document {
                name: "report.pdf".to_owned(),
                mime: "application/pdf".to_owned(),
                data_base64: "not base64".to_owned(),
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "invalid_attachment_data");
    }

    #[tokio::test]
    async fn audio_attachments_are_transcribed_into_model_context() {
        let (state, principal) = test_state_and_principal();
        let data = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4]);
        let parts = build_run_parts(
            &state,
            principal,
            "summarize this voice note",
            vec![RunAttachmentInput::Audio {
                name: "note.mp3".to_owned(),
                mime: "audio/mpeg".to_owned(),
                data_base64: data,
            }],
        )
        .await
        .unwrap();
        assert!(matches!(
            &parts[1],
            Part::Attachment { name, mime, text }
                if name == "note.mp3"
                    && mime == "audio/mpeg"
                    && text == "transcript of note.mp3"
        ));
    }

    #[tokio::test]
    async fn unsupported_audio_mime_is_rejected() {
        let (state, principal) = test_state_and_principal();
        let error = build_run_parts(
            &state,
            principal,
            "listen",
            vec![RunAttachmentInput::Audio {
                name: "note.bin".to_owned(),
                mime: "application/octet-stream".to_owned(),
                data_base64: "AQID".to_owned(),
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "unsupported_attachment_type");
    }

    #[tokio::test]
    async fn video_attachments_extract_frames_and_transcript() {
        let (state, principal) = test_state_and_principal();
        let state = state.with_video_processor(std::sync::Arc::new(FixedVideoProcessor));
        let data = base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4]);
        let parts = build_run_parts(
            &state,
            principal,
            "what happens in this video?",
            vec![RunAttachmentInput::Video {
                name: "demo.mp4".to_owned(),
                mime: "video/mp4".to_owned(),
                data_base64: data,
            }],
        )
        .await
        .unwrap();
        assert!(matches!(
            &parts[1],
            Part::Attachment { name, mime, text }
                if name == "demo.mp4"
                    && mime == "video/mp4"
                    && text.contains("Video attachment: demo.mp4")
                    && text.contains("Duration: 12.5s")
                    && text.contains("Resolution: 640x360")
                    && text.contains("Audio transcript:\ntranscript of demo.mp4.mp3")
        ));
        assert!(matches!(
            &parts[2],
            Part::Image { url } if url == "data:image/jpeg;base64,AAAA"
        ));
        assert!(matches!(
            &parts[3],
            Part::Image { url } if url == "data:image/jpeg;base64,BBBB"
        ));
    }

    #[tokio::test]
    async fn unsupported_video_mime_and_missing_processor_are_rejected() {
        let (state, principal) = test_state_and_principal();
        let error = build_run_parts(
            &state,
            principal,
            "watch this",
            vec![RunAttachmentInput::Video {
                name: "clip.bin".to_owned(),
                mime: "application/octet-stream".to_owned(),
                data_base64: "AQID".to_owned(),
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "unsupported_attachment_type");

        let state = state.with_video_processor(std::sync::Arc::new(UnavailableVideoProcessor));
        let error = build_run_parts(
            &state,
            principal,
            "watch this",
            vec![RunAttachmentInput::Video {
                name: "clip.mp4".to_owned(),
                mime: "video/mp4".to_owned(),
                data_base64: "AQID".to_owned(),
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "video_processor_unavailable");
    }

    #[test]
    fn video_library_files_use_the_video_kind_and_limit() {
        assert_eq!(
            user_file_kind_and_limit("video/mp4"),
            Some(("video", MAX_USER_VIDEO_FILE_BYTES))
        );
        assert_eq!(user_file_max_bytes("video"), MAX_USER_VIDEO_FILE_BYTES);
    }
}

#[cfg(test)]
mod compliance_export_tests {
    use super::compliance_csv_cell;

    #[test]
    fn compliance_csv_cells_are_protected_from_spreadsheet_formulas() {
        assert_eq!(compliance_csv_cell("=SUM(1,1)"), "\"'=SUM(1,1)\"");
        assert_eq!(compliance_csv_cell("@cmd"), "'@cmd");
        assert_eq!(compliance_csv_cell("ordinary"), "ordinary");
    }
}
