//! NSH gateway: the HTTP and SSE surface consumed by the lanting clients.
//!
//! The gateway is stateless: it authenticates the caller (M0 dev bearer token,
//! see `crates/auth`), authorizes the action (`crates/authz`), and reads or
//! writes through [`Backend`], which pins every statement to the caller's
//! tenant. Run events are never buffered here — `GET /runs/{id}/events`
//! replays them from `run_events` and then tails the log, so a restart or a
//! second replica sees exactly the same sequence (ADR 0003).
//!
//! The paths and payloads are aligned with `apps/client/src/api.ts` and
//! `apps/client/src/sse.ts`; see [`routes`] for the route table.

pub mod agent_builder;
pub mod agent_oauth;
pub mod builder_profile;
pub mod collab;
pub mod computer_ops;
pub mod error;
pub mod feishu;
pub mod github;
pub mod gitlab;
pub mod local_executor;
pub mod mcp_app;
pub mod mcp_oauth;
pub mod model_services;
pub mod network_policy;
pub mod predictions;
pub mod rate_limit;
pub mod routes;
pub mod scim;
pub mod skill_files;
pub mod speech;
pub mod sse;
pub mod state;
pub mod terminal;
pub mod video;

pub use agent_builder::{AgentDraftError, AgentDraftView};
pub use agent_oauth::{AgentActionOAuthCompletion, AgentActionOAuthError, AgentActionOAuthStart};
pub use builder_profile::{
    BuilderDomainVerifier, HttpBuilderDomainVerifier, NormalizedBuilderWebsite,
    normalize_builder_website,
};
pub use collab::{CollabHub, CursorPosition, Participant};
pub use computer_ops::{
    ComputerOps, ComputerOpsError, DEFAULT_COMPUTERD_HTTP_URL, ENV_COMPUTERD_HTTP_URL,
    HttpComputerOps,
};
pub use error::ApiError;
pub use github::{
    DEFAULT_GITHUB_API_URL, ENV_GITHUB_API_URL, GitHubConnectionError, GitHubConnectionView,
};
pub use gitlab::{
    DEFAULT_GITLAB_API_URL, ENV_GITLAB_API_URL, GitLabConnectionError, GitLabConnectionView,
};
pub use mcp_app::McpAppCallError;
pub use mcp_oauth::{McpOAuthCompletion, McpOAuthError, McpOAuthStart, McpOAuthStartInput};
pub use predictions::{PredictionError, PredictionView};
pub use rate_limit::RateLimiter;
pub use speech::{AudioTranscriptionInput, SpeechClip, SpeechError, SpeechInput};
pub use state::{
    AGENT_STORE_CATEGORIES, ActivityItemView, ActivityView, AgentActionInput, AgentActionView,
    AgentHookInput, AgentHookView, AgentPatch, AgentShareView, AgentStoreAnalyticsDayView,
    AgentStoreAnalyticsView, AgentStoreFilter, AgentStoreListingView, AgentStoreSort,
    AgentVersionView, AgentView, AppState, ApprovalView, ArtifactCollabEdit, ArtifactCollabResult,
    ArtifactCommentView, ArtifactExportDownloadView, ArtifactExportInput, ArtifactExportView,
    ArtifactPatch, ArtifactShareView, ArtifactVersionView, ArtifactView, AuditEventView,
    AuditWebhookView, Backend, BuilderProfileView, CitationView, CollectionView,
    ComplianceConversationView, ComplianceExportView, ComplianceFilterView, ComplianceMessageView,
    ComplianceSearchFilter, ComputerView, CreateSessionInput, CreatedAgentShareView,
    CreatedArtifactShareView, CreatedInvitationView, CreatedProjectShareView,
    CreatedSessionShareView, CreatedTaskShareView, CreatedTaskWebhookView, CredentialView,
    DEFAULT_MODEL, DocumentView, EnvironmentProfileInput, EnvironmentProfileView,
    EnvironmentSecretView, FileExportDownloadView, FileExportInput, FileExportView, ImportAgent,
    ImportChat, ImportCounts, ImportHook, ImportMcpServer, ImportMemory, ImportMessage,
    ImportMessageRole, ImportProject, ImportPrompt, ImportSkill, ImportedArtifactShareView,
    InvitationView, KnowledgeSearchRequest, LockedChatError, LockedChatPinView,
    LockedChatUnlockView, McpOAuthConnectionView, McpServerPatchInput, McpServerView, MeView,
    MediaItemView, MemberView, MembershipView, MemoryPatch, MemoryView, MessageAuthorView,
    MessageFeedbackView, MyPublicProfileView, NewAgentInput, NewArtifactInput, NewDocumentInput,
    NewMcpServerInput, NewMemoryInput, NewProjectInput, NewSkillInput, NewTaskInput,
    NewUserFileInput, NotificationView, PatView, PgAccessTokenResolver, PgBackend,
    PgPrincipalResolver, ProjectMemberView, ProjectPatch, ProjectShareView, ProjectView,
    PromptView, PublicAgentShareView, PublicArtifactShareView, PublicProfileSiteView,
    PublicProfileView, PublicProjectShareView, PublicSessionShareView, PublicShareMessage,
    PublicSiteView, PublicTaskShareView, PublishSiteInput, PulseDigestView, PulseItemView,
    RunOptions, RunTreeNodeView, RunView, SamlAuthCodeRow, SamlAuthRequestInput,
    SamlAuthRequestRow, SamlLoginCompletion, ScheduledTaskView, ScimTokenAuth, ScimUserUpdate,
    ScimUserView, SearchHitView, ServiceAccountTokenView, ServiceAccountView, SessionBranchView,
    SessionBulkAction, SessionBulkInput, SessionBulkResultView, SessionDraftView,
    SessionExportData, SessionFamilyView, SessionFilter, SessionParticipantView, SessionPatch,
    SessionReadCursorView, SessionShareView, SessionView, SiteView, SkillPatchInput, SkillView,
    SpaceSettingsView, SpaceView, TaskPatch, TaskShareView, TaskWebhookView, UsageBreakdownView,
    UsageDayView, UsageMemberView, UsageModelView, UsageView, UserFileView, WorkspaceDomainView,
    WorkspaceImportBundle, WorkspaceImportInput, WorkspaceImportPreview, WorkspaceImportResult,
    WorkspaceSearchView,
};
pub use terminal::{
    DEFAULT_COMPUTERD_URL, DEFAULT_STREAM_URL, ENV_COMPUTERD_URL, ENV_STREAM_URL,
    TerminalConnector, TerminalError, TerminalStream, WsTerminalConnector,
};
pub use video::{
    ExtractedAudio, FfmpegVideoProcessor, MAX_VIDEO_BYTES, ProcessedVideo, VideoError,
    VideoProcessor,
};

use axum::Extension;
use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_SECURITY_POLICY, X_CONTENT_TYPE_OPTIONS};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use lanting_auth::{AuthState, SPACE_HEADER};
use sha2::{Digest, Sha256};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

/// Upper bound for HTTP requests. Individual attachments are bounded by type;
/// this leaves room for a 25 MiB audio attachment encoded as base64 and a few
/// compressed images.
pub const MAX_REQUEST_BYTES: usize = 36 * 1024 * 1024;
pub(crate) const LOCKED_CHAT_HEADER: &str = "x-lanting-locked-chat";

async fn scope_request_actor(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let authorization = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let requested_space = request
        .headers()
        .get(SPACE_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok());
    if let Ok(principal) = state
        .auth
        .authenticate_with_space(authorization.as_deref(), requested_space)
        .await
    {
        let allowed_ip_cidrs = match state
            .backend
            .get_space_ip_allowlist(principal.tenant_id, principal.space_id)
            .await
        {
            Ok(allowed) => allowed,
            Err(error) => {
                tracing::error!(%error, "could not load workspace IP allowlist");
                return ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "network_policy_unavailable",
                    "workspace network policy is temporarily unavailable",
                )
                .into_response();
            }
        };
        if !allowed_ip_cidrs.is_empty() {
            let peer = request
                .extensions()
                .get::<ConnectInfo<std::net::SocketAddr>>()
                .map(|ConnectInfo(address)| address.ip());
            let forwarded_for: Vec<String> = request
                .headers()
                .get_all("x-forwarded-for")
                .iter()
                .filter_map(|value| value.to_str().ok())
                .map(str::to_owned)
                .collect();
            let client_ip =
                network_policy::resolve_client_ip(peer, &forwarded_for, &state.trusted_proxy_cidrs);
            if !client_ip.is_some_and(|ip| network_policy::ip_is_allowed(ip, &allowed_ip_cidrs)) {
                let backend = state.backend.clone();
                tokio::spawn(async move {
                    let _ = backend
                        .record_audit(
                            principal.tenant_id,
                            principal.space_id,
                            principal.user_id,
                            "network.ip_blocked",
                        )
                        .await;
                });
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "ip_not_allowed",
                    "the caller IP address is not allowed by this workspace",
                )
                .into_response();
            }
        }
        let unlock_hash = request
            .headers()
            .get(LOCKED_CHAT_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|token| hex::encode(Sha256::digest(token.as_bytes())));
        request.extensions_mut().insert(principal);
        return state::scope_locked_chat_unlock(
            unlock_hash,
            state::scope_actor(principal, next.run(request)),
        )
        .await;
    }
    next.run(request).await
}

/// Builds the gateway router.
///
/// The route table mirrors `apps/client/src/api.ts`:
///
/// ```text
/// GET    /healthz
/// GET    /auth/config
/// GET    /auth/saml/metadata
/// GET    /auth/saml/login?redirect_uri=&state=
/// POST   /auth/saml/acs
/// POST   /auth/saml/exchange
/// GET    /me/locked-chat-pin
/// PUT    /me/locked-chat-pin
/// DELETE /me/locked-chat-pin
/// POST   /me/locked-chat/unlock
/// GET    /sessions/locked
/// POST   /sessions/{id}/lock
/// POST   /sessions/{id}/unlock
/// GET    /github/connection
/// PUT    /github/connection
/// DELETE /github/connection
/// GET    /gitlab/connection
/// PUT    /gitlab/connection
/// DELETE /gitlab/connection
/// GET    /hooks
/// POST   /hooks
/// PUT    /hooks/{id}
/// DELETE /hooks/{id}
/// GET    /me/public-profile
/// PUT    /me/public-profile
/// PUT    /me/public-profile/sites/{site_id}
/// DELETE /me/public-profile/sites/{site_id}
/// GET    /profiles/{slug}
/// GET    /profiles/{slug}/json
/// GET    /projects
/// POST   /projects
/// PATCH  /projects/{id}
/// DELETE /projects/{id}
/// GET    /projects/{id}/members
/// PUT    /projects/{id}/members/{user_id}
/// DELETE /projects/{id}/members/{user_id}
/// GET    /projects/{id}/shares
/// POST   /projects/{id}/shares
/// GET    /project-shares/{token}
/// GET    /project-shares/{token}/json
/// POST   /project-shares/{token}/import
/// DELETE /project-shares/{id}
/// GET    /sessions?project_id=&archived=
/// POST   /sessions
/// GET    /sessions/search?q=&project_id=&archived=
/// GET    /search?q=&limit=
/// PATCH  /sessions/{id}
/// DELETE /sessions/{id}
/// GET    /sessions/{id}/draft
/// PUT    /sessions/{id}/draft
/// GET    /sessions/{id}/messages?limit=
/// POST   /sessions/{id}/prediction
/// GET    /sessions/{id}/export?format=
/// POST   /sessions/{id}/runs
/// POST   /sessions/{id}/branches
/// GET    /sessions/{id}/feedback
/// PUT    /messages/{id}/feedback
/// GET    /sessions/{id}/shares
/// POST   /sessions/{id}/shares
/// GET    /shares/{token}
/// GET    /shares/{token}/json
/// GET    /media/{token}
/// POST   /audio/speech
/// DELETE /shares/{id}
/// POST   /runs/{id}/cancel
/// GET    /runs/{id}/events?from_seq=N
/// GET    /runs/{id}/approvals
/// POST   /approvals/{id}
/// GET    /models
/// GET    /usage?from=&to=
/// GET    /credentials
/// POST   /credentials
/// DELETE /credentials/{id}
/// GET    /collections
/// POST   /collections
/// DELETE /collections/{id}
/// GET    /documents?collection_id=
/// POST   /documents
/// POST   /documents/uploads
/// DELETE /documents/{id}
/// GET    /knowledge/search?q=&collection_id=&top_k=
/// GET    /chunks/{id}
/// GET    /memories
/// POST   /memories
/// PATCH  /memories/{id}
/// DELETE /memories/{id}
/// GET    /agents
/// POST   /agents
/// DELETE /agents/{id}
/// GET    /api-keys
/// POST   /api-keys
/// DELETE /api-keys/{id}
/// POST   /mcp
/// GET    /computers
/// POST   /computers
/// GET    /computers/{id}
/// DELETE /computers/{id}
/// GET    /computers/{id}/terminal
/// GET    /computers/{id}/stream
/// POST   /computers/{id}/exec
/// GET    /computers/{id}/fs
/// GET    /computers/{id}/fs/read
/// PUT    /computers/{id}/fs/write
/// GET    /activity?limit=
/// GET    /tasks
/// POST   /tasks/{id}/webhook
/// DELETE /tasks/{id}/webhook
/// POST   /task-webhooks/{token}
/// POST   /tasks/{id}/shares
/// GET    /tasks/{id}/shares
/// GET    /task-shares/{token}
/// GET    /task-shares/{token}/json
/// POST   /task-shares/{token}/import
/// DELETE /task-shares/{id}
/// GET    /artifacts/{id}/site
/// POST   /artifacts/{id}/site
/// DELETE /artifacts/{id}/site
/// GET    /sites
/// GET    /sites/{slug}
/// GET    /sites/{slug}/json
/// POST   /sites/{slug}/remix
/// ```
pub fn build_router(state: AppState) -> Router {
    // The `Auth` extractor reads `AuthState` from the request extensions, so
    // the extractor stays usable for any router state.
    let auth: AuthState = state.auth.clone();

    let mut router = Router::new()
        .route("/healthz", get(routes::healthz))
        .route("/readyz", get(routes::readyz))
        .route(
            "/internal/egress/credentials",
            post(routes::egress_credentials),
        )
        .route("/auth/config", get(routes::auth_config))
        .route(
            "/local-executor/devices",
            get(local_executor::list_devices).post(local_executor::register_device),
        )
        .route("/local-executor/jobs/next", get(local_executor::next_job))
        .route(
            "/local-executor/files",
            get(local_executor::list_owned_files),
        )
        .route(
            "/local-executor/files/read",
            get(local_executor::read_owned_file),
        )
        .route(
            "/local-executor/grants",
            post(local_executor::register_workspace_grant),
        )
        .route(
            "/local-executor/jobs/{id}/result",
            post(local_executor::complete_job),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/exec",
            post(local_executor::proxy_exec),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/fs",
            get(local_executor::proxy_list),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/fs/read",
            get(local_executor::proxy_read),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/fs/write",
            put(local_executor::proxy_write),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/fs/write-bytes",
            put(local_executor::proxy_write_bytes),
        )
        .route(
            "/local-executor/proxy/{tenant_id}/{space_id}/{user_id}/browser",
            post(local_executor::proxy_browser),
        )
        .route("/platform/me", get(local_executor::platform_status))
        .route("/feishu-bots", get(feishu::list).post(feishu::create))
        .route("/feishu-bots/{id}", delete(feishu::delete))
        .route("/feishu-bots/{id}/bind", post(feishu::bind_identity))
        .route("/feishu-bots/{id}/oauth/start", post(feishu::start_oauth))
        .route("/feishu-oauth/callback", get(feishu::oauth_callback))
        .route(
            "/model-services",
            get(model_services::list).post(model_services::create),
        )
        .route("/model-services/{id}", delete(model_services::revoke))
        .route("/skills/{id}/files", get(skill_files::list))
        .route("/skills/{id}/files/content", get(skill_files::content))
        .route(
            "/platform/admins",
            get(local_executor::list_platform_admins).post(local_executor::grant_platform_admin),
        )
        .route(
            "/platform/admins/{user_id}",
            delete(local_executor::revoke_platform_admin),
        )
        .route(
            "/platform/spaces",
            get(local_executor::list_platform_spaces).post(local_executor::create_platform_space),
        )
        .route(
            "/platform/spaces/{tenant_id}/{space_id}/members",
            get(local_executor::list_platform_members)
                .put(local_executor::set_platform_member_role),
        )
        .route(
            "/platform/spaces/{tenant_id}/{space_id}/members/{user_id}",
            delete(local_executor::remove_platform_member),
        )
        .route("/auth/password/login", post(routes::password_login))
        .route("/auth/password/change", post(routes::change_password))
        .route("/auth/setup", post(routes::complete_initial_setup))
        .route("/auth/saml/metadata", get(routes::saml_metadata))
        .route("/auth/saml/login", get(routes::saml_login))
        .route("/auth/saml/acs", post(routes::saml_acs))
        .route("/auth/saml/exchange", post(routes::saml_exchange))
        .route(
            "/me",
            get(routes::me)
                .patch(routes::update_me)
                .delete(routes::delete_me),
        )
        .route(
            "/me/builder-profile",
            get(routes::get_builder_profile).put(routes::update_builder_profile),
        )
        .route(
            "/me/builder-profile/verify",
            post(routes::verify_builder_profile),
        )
        .route(
            "/me/public-profile",
            get(routes::get_my_public_profile).put(routes::update_my_public_profile),
        )
        .route(
            "/me/public-profile/sites/{site_id}",
            put(routes::add_my_public_profile_site).delete(routes::remove_my_public_profile_site),
        )
        .route(
            "/me/environment-secrets",
            get(routes::list_environment_secrets),
        )
        .route(
            "/me/environment-secrets/{name}",
            put(routes::upsert_environment_secret).delete(routes::delete_environment_secret),
        )
        .route("/profiles/{slug}", get(routes::public_profile))
        .route("/profiles/{slug}/json", get(routes::public_profile_json))
        .route("/me/export", get(routes::export_me))
        .route("/imports/preview", post(routes::preview_workspace_import))
        .route("/imports", post(routes::import_workspace))
        .route("/imports/scan", post(routes::scan_workspace_import))
        .route(
            "/imports/scan/import",
            post(routes::import_scanned_sessions),
        )
        .route(
            "/me/locked-chat-pin",
            get(routes::get_locked_chat_pin)
                .put(routes::set_locked_chat_pin)
                .delete(routes::remove_locked_chat_pin),
        )
        .route("/me/locked-chat/unlock", post(routes::unlock_locked_chat))
        .route(
            "/spaces",
            get(routes::list_spaces).post(routes::create_space),
        )
        .route(
            "/spaces/{id}",
            patch(routes::update_space).delete(routes::delete_space),
        )
        .route("/workspace/config", get(routes::get_team_config))
        .route(
            "/plugins",
            get(routes::list_plugins).post(routes::create_plugin),
        )
        .route(
            "/plugins/{id}",
            patch(routes::update_plugin).delete(routes::delete_plugin),
        )
        .route(
            "/members",
            get(routes::list_members).post(routes::add_member),
        )
        .route(
            "/members/{user_id}",
            patch(routes::update_member).delete(routes::delete_member),
        )
        .route(
            "/invitations",
            get(routes::list_invitations).post(routes::create_invitation),
        )
        .route("/invitations/{id}", delete(routes::revoke_invitation))
        .route(
            "/invitations/{token}/accept",
            post(routes::accept_invitation),
        )
        .route(
            "/scim/v2/ServiceProviderConfig",
            get(scim::service_provider_config),
        )
        .route("/scim/v2/ResourceTypes", get(scim::resource_types))
        .route("/scim/v2/Schemas", get(scim::schemas))
        .route(
            "/scim/v2/Users",
            get(scim::list_users).post(scim::create_user),
        )
        .route(
            "/scim/v2/Users/{id}",
            get(scim::get_user)
                .put(scim::replace_user)
                .patch(scim::patch_user)
                .delete(scim::delete_user),
        )
        .route(
            "/scim/v2/Groups",
            get(scim::list_groups).post(scim::create_group),
        )
        .route(
            "/scim/v2/Groups/{id}",
            get(scim::get_group)
                .put(scim::replace_group)
                .patch(scim::patch_group)
                .delete(scim::delete_group),
        )
        .route("/audit-events", get(routes::list_audit_events))
        .route("/audit-events/export", get(routes::export_audit_events))
        .route(
            "/compliance/conversations",
            get(routes::search_compliance_conversations),
        )
        .route("/compliance/export", get(routes::export_compliance))
        .route("/mcp", post(routes::mcp_rpc))
        .route(
            "/projects",
            get(routes::list_projects).post(routes::create_project),
        )
        .route(
            "/projects/{id}",
            patch(routes::update_project).delete(routes::delete_project),
        )
        .route(
            "/projects/{id}/shares",
            get(routes::list_project_shares).post(routes::create_project_share),
        )
        .route("/projects/{id}/members", get(routes::list_project_members))
        .route(
            "/projects/{id}/members/{user_id}",
            put(routes::set_project_member).delete(routes::remove_project_member),
        )
        .route(
            "/project-shares/{id}",
            get(routes::public_project_share).delete(routes::revoke_project_share),
        )
        .route(
            "/project-shares/{token}/json",
            get(routes::public_project_share_json),
        )
        .route(
            "/project-shares/{token}/import",
            post(routes::import_project_share),
        )
        .route(
            "/sessions",
            get(routes::list_sessions).post(routes::create_session),
        )
        .route("/sessions/search", get(routes::search_sessions))
        .route("/sessions/locked", get(routes::list_locked_sessions))
        .route("/sessions/bulk", post(routes::bulk_sessions))
        .route("/search", get(routes::search_workspace))
        .route(
            "/sessions/{id}",
            patch(routes::update_session).delete(routes::delete_session),
        )
        .route("/sessions/{id}/lock", post(routes::lock_session))
        .route("/sessions/{id}/unlock", post(routes::unlock_session))
        .route(
            "/sessions/{id}/draft",
            get(routes::get_session_draft).put(routes::save_session_draft),
        )
        .route(
            "/sessions/{id}/messages",
            get(routes::list_messages).post(routes::create_session_message),
        )
        .route("/sessions/{id}/turns", get(routes::list_session_turns))
        .route(
            "/sessions/{id}/prediction",
            post(routes::predict_session_message),
        )
        .route(
            "/sessions/{id}/participants",
            get(routes::list_session_participants).post(routes::add_session_participants),
        )
        .route(
            "/sessions/{id}/participants/{user_id}",
            delete(routes::remove_session_participant),
        )
        .route(
            "/sessions/{id}/message-authors",
            get(routes::list_message_authors),
        )
        .route(
            "/sessions/{id}/reads",
            get(routes::list_session_read_cursors).post(routes::mark_session_read),
        )
        .route("/sessions/{id}/export", get(routes::export_session))
        .route("/sessions/{id}/family", get(routes::session_family))
        .route("/sessions/{id}/runs", post(routes::create_run))
        .route("/sessions/{id}/branches", post(routes::create_branch))
        .route("/sessions/{id}/plans", get(routes::list_plans))
        .route("/plans/{id}", patch(routes::update_plan))
        .route("/plans/{id}/confirm", post(routes::confirm_plan))
        .route("/sessions/{id}/goals", get(routes::list_goals))
        .route("/goals/{id}", patch(routes::update_goal))
        .route("/goals/{id}/start", post(routes::start_goal))
        .route("/goals/{id}/resume", post(routes::resume_goal))
        .route("/goals/{id}/pause", post(routes::pause_goal))
        .route("/goals/{id}/cancel", post(routes::cancel_goal))
        .route("/goals/{id}/complete", post(routes::complete_goal))
        .route(
            "/sessions/{id}/feedback",
            get(routes::list_message_feedback),
        )
        .route(
            "/sessions/{id}/shares",
            get(routes::list_session_shares).post(routes::create_session_share),
        )
        .route("/tasks", get(routes::list_tasks).post(routes::create_task))
        .route(
            "/tasks/{id}",
            patch(routes::update_task).delete(routes::delete_task),
        )
        .route("/tasks/{id}/run-now", post(routes::trigger_task))
        .route(
            "/tasks/{id}/webhook",
            post(routes::create_task_webhook).delete(routes::revoke_task_webhook),
        )
        .route("/task-webhooks/{token}", post(routes::trigger_task_webhook))
        .route(
            "/connectors",
            get(routes::list_connectors).post(routes::create_connector),
        )
        .route(
            "/connectors/{id}",
            patch(routes::update_connector).delete(routes::delete_connector),
        )
        .route(
            "/connectors/{id}/rotate-token",
            post(routes::rotate_connector_token),
        )
        .route("/connectors/{id}/trigger", post(routes::trigger_connector))
        .route(
            "/connector-webhooks/{token}",
            post(routes::trigger_task_webhook),
        )
        .route(
            "/tasks/{id}/shares",
            get(routes::list_task_shares).post(routes::create_task_share),
        )
        .route(
            "/task-shares/{id}",
            get(routes::public_task_share).delete(routes::revoke_task_share),
        )
        .route(
            "/task-shares/{token}/json",
            get(routes::public_task_share_json),
        )
        .route(
            "/task-shares/{token}/import",
            post(routes::import_task_share),
        )
        .route(
            "/artifacts/{id}/site",
            get(routes::get_artifact_site)
                .post(routes::publish_artifact_site)
                .delete(routes::unpublish_artifact_site),
        )
        .route("/sites", get(routes::list_sites))
        .route("/sites/{slug}", get(routes::public_site))
        .route("/sites/{slug}/json", get(routes::public_site_json))
        .route("/sites/{slug}/remix", post(routes::remix_site))
        .route("/pulse", get(routes::list_pulse))
        .route("/pulse/generate", post(routes::generate_pulse))
        .route("/pulse/{id}/read", post(routes::mark_pulse_read))
        .route("/activity", get(routes::get_activity))
        .route("/notifications", get(routes::list_notifications))
        .route(
            "/notifications/read-all",
            post(routes::mark_all_notifications_read),
        )
        .route(
            "/notifications/{id}/read",
            post(routes::mark_notification_read),
        )
        .route(
            "/sessions/{id}/artifacts",
            get(routes::list_artifacts).post(routes::create_artifact),
        )
        .route(
            "/artifacts/{id}",
            get(routes::get_artifact)
                .patch(routes::update_artifact)
                .delete(routes::delete_artifact),
        )
        .route("/artifacts", get(routes::list_space_artifacts))
        .route(
            "/artifacts/{id}/versions",
            get(routes::list_artifact_versions),
        )
        .route(
            "/artifacts/{id}/comments",
            get(routes::list_artifact_comments).post(routes::create_artifact_comment),
        )
        .route(
            "/artifacts/{id}/comments/{comment_id}",
            patch(routes::resolve_artifact_comment).delete(routes::delete_artifact_comment),
        )
        .route(
            "/artifacts/{id}/versions/{version}/restore",
            post(routes::restore_artifact_version),
        )
        .route(
            "/artifacts/{id}/exports",
            post(routes::create_artifact_export),
        )
        .route(
            "/artifact-exports/{token}",
            get(routes::public_artifact_export),
        )
        .route(
            "/artifacts/{id}/shares",
            get(routes::list_artifact_shares).post(routes::create_artifact_share),
        )
        .route(
            "/artifact-shares/{id}",
            get(routes::public_artifact_share).delete(routes::revoke_artifact_share),
        )
        .route(
            "/artifact-shares/{token}/json",
            get(routes::public_artifact_share_json),
        )
        .route(
            "/artifact-shares/{token}/import",
            post(routes::import_artifact_share),
        )
        .route("/artifacts/{id}/collab", get(routes::artifact_collab))
        .route("/messages/{id}/feedback", put(routes::set_message_feedback))
        .route(
            "/shares/{id}",
            get(routes::public_session_share).delete(routes::revoke_session_share),
        )
        .route(
            "/shares/{token}/json",
            get(routes::public_session_share_json),
        )
        .route("/shares/{token}/fork", post(routes::fork_session_share))
        .route("/media/{token}", get(routes::public_generated_media))
        .route("/media", get(routes::list_generated_media))
        .route(
            "/prompts",
            get(routes::list_prompts).post(routes::create_prompt),
        )
        .route(
            "/prompts/{id}",
            patch(routes::update_prompt).delete(routes::delete_prompt),
        )
        .route("/audio/speech", post(routes::synthesize_speech))
        .route("/runs/{id}/cancel", post(routes::cancel_run))
        .route("/runs/{id}/tree", get(routes::run_tree))
        .route("/runs/{id}/events", get(routes::run_events))
        .route("/runs/{id}/approvals", get(routes::list_run_approvals))
        .route("/approvals/{id}", post(routes::decide_approval))
        .route("/models", get(routes::list_models))
        .route("/providers", get(routes::list_providers))
        .route(
            "/model-configs",
            get(routes::list_model_configs).post(routes::create_model_config),
        )
        .route(
            "/model-configs/fetch-models",
            post(routes::fetch_model_config_models),
        )
        .route(
            "/model-configs/{id}",
            patch(routes::update_model_config).delete(routes::delete_model_config),
        )
        .route("/usage", get(routes::usage_summary))
        .route("/usage/breakdown", get(routes::usage_breakdown))
        .route(
            "/credentials",
            get(routes::list_credentials).post(routes::create_credential),
        )
        .route(
            "/credentials/{id}",
            patch(routes::update_credential).delete(routes::delete_credential),
        )
        .route(
            "/collections",
            get(routes::list_collections).post(routes::create_collection),
        )
        .route(
            "/collections/{id}",
            patch(routes::rename_collection).delete(routes::delete_collection),
        )
        .route(
            "/documents",
            get(routes::list_documents).post(routes::create_document),
        )
        .route("/documents/uploads", post(routes::create_document_upload))
        .route("/documents/{id}", delete(routes::delete_document))
        .route(
            "/files",
            get(routes::list_user_files).post(routes::upload_user_file),
        )
        .route(
            "/files/{id}",
            get(routes::get_user_file).delete(routes::delete_user_file),
        )
        .route("/files/{id}/content", get(routes::get_user_file_content))
        .route("/files/{id}/exports", post(routes::create_file_export))
        .route("/file-exports/{token}", get(routes::public_file_export))
        .route("/knowledge/search", get(routes::search_knowledge))
        .route("/chunks/{id}", get(routes::get_citation))
        .route(
            "/memories",
            get(routes::list_memories).post(routes::create_memory),
        )
        .route(
            "/memories/{id}",
            patch(routes::update_memory).delete(routes::delete_memory),
        )
        .route(
            "/mcp-servers",
            get(routes::list_mcp_servers).post(routes::create_mcp_server),
        )
        .route("/mcp-apps/call", post(routes::call_mcp_app_tool))
        .route(
            "/mcp-servers/{id}",
            patch(routes::update_mcp_server).delete(routes::delete_mcp_server),
        )
        .route(
            "/mcp-servers/oauth/callback",
            get(routes::mcp_oauth_callback),
        )
        .route(
            "/mcp-servers/{id}/oauth/start",
            post(routes::start_mcp_oauth),
        )
        .route(
            "/mcp-servers/{id}/oauth",
            delete(routes::disconnect_mcp_oauth),
        )
        .route(
            "/mcp-servers/{id}/oauth/{connection_id}",
            delete(routes::disconnect_mcp_oauth_account),
        )
        .route(
            "/mcp-servers/{id}/oauth/{connection_id}/default",
            put(routes::set_default_mcp_oauth_account),
        )
        .route(
            "/github/connection",
            get(routes::get_github_connection)
                .put(routes::connect_github_connection)
                .delete(routes::disconnect_github_connection),
        )
        .route(
            "/gitlab/connection",
            get(routes::get_gitlab_connection)
                .put(routes::connect_gitlab_connection)
                .delete(routes::disconnect_gitlab_connection),
        )
        .route(
            "/hooks",
            get(routes::list_agent_hooks).post(routes::create_agent_hook),
        )
        .route(
            "/hooks/{id}",
            put(routes::update_agent_hook).delete(routes::delete_agent_hook),
        )
        .route("/skills", get(routes::list_skills))
        .route("/skills/import", post(routes::import_skills))
        .route(
            "/skills/{id}",
            delete(routes::delete_skill).patch(routes::update_skill),
        )
        .route(
            "/space/settings",
            get(routes::get_space_settings).patch(routes::update_space_settings),
        )
        .route(
            "/space/domains",
            get(routes::list_workspace_domains).post(routes::create_workspace_domain),
        )
        .route(
            "/space/domains/{id}",
            delete(routes::delete_workspace_domain),
        )
        .route(
            "/space/domains/{id}/verify",
            post(routes::verify_workspace_domain),
        )
        .route(
            "/space/audit-webhook",
            get(routes::get_audit_webhook).put(routes::update_audit_webhook),
        )
        .route(
            "/space/audit-webhook/rotate-secret",
            post(routes::rotate_audit_webhook_secret),
        )
        .route(
            "/space/audit-webhook/test",
            post(routes::test_audit_webhook),
        )
        .route(
            "/api-keys",
            get(routes::list_api_keys).post(routes::create_api_key),
        )
        .route("/api-keys/{id}", delete(routes::delete_api_key))
        .route(
            "/service-accounts",
            get(routes::list_service_accounts).post(routes::create_service_account),
        )
        .route(
            "/service-accounts/{id}",
            get(routes::get_service_account)
                .patch(routes::set_service_account_enabled)
                .delete(routes::delete_service_account),
        )
        .route(
            "/service-accounts/{id}/tokens",
            get(routes::list_service_account_tokens).post(routes::create_service_account_token),
        )
        .route(
            "/service-accounts/{id}/tokens/{token_id}",
            delete(routes::revoke_service_account_token),
        );

    if routes::experimental_features_enabled() {
        router = router
            .route(
                "/agents",
                get(routes::list_agents).post(routes::create_agent),
            )
            .route("/agent-actions/openapi", post(routes::import_agent_actions))
            .route("/agent-builder/draft", post(routes::draft_agent))
            .route(
                "/agent-actions/oauth/callback",
                get(routes::agent_action_oauth_callback),
            )
            .route(
                "/agents/{id}",
                patch(routes::update_agent).delete(routes::delete_agent),
            )
            .route(
                "/agents/{id}/store",
                get(routes::get_agent_store_listing)
                    .put(routes::publish_agent_store_listing)
                    .delete(routes::unpublish_agent_store_listing),
            )
            .route(
                "/agents/{id}/store/analytics",
                get(routes::get_agent_store_analytics),
            )
            .route("/agent-store", get(routes::list_agent_store))
            .route("/agent-store/policy", get(routes::get_agent_store_policy))
            .route(
                "/agent-store/{id}",
                get(routes::get_agent_store_listing_public),
            )
            .route(
                "/agent-store/{id}/public",
                get(routes::public_agent_store_page),
            )
            .route(
                "/agent-store/{id}/public.json",
                get(routes::public_agent_store_json),
            )
            .route(
                "/agent-store/{id}/install",
                post(routes::install_agent_store_listing),
            )
            .route(
                "/agent-store/{id}/update",
                post(routes::update_agent_store_installation),
            )
            .route(
                "/agent-store/{id}/update-preview",
                get(routes::preview_agent_store_installation_update),
            )
            .route(
                "/agent-store/{id}/update-copy",
                post(routes::save_agent_store_update_copy),
            )
            .route(
                "/agent-store/{id}/favorite",
                put(routes::favorite_agent_store_listing)
                    .delete(routes::unfavorite_agent_store_listing),
            )
            .route(
                "/agents/{id}/actions/{action_name}/oauth/start",
                post(routes::start_agent_action_oauth),
            )
            .route(
                "/agents/{id}/actions/{action_name}/oauth",
                delete(routes::disconnect_agent_action_oauth),
            )
            .route("/agents/{id}/versions", get(routes::list_agent_versions))
            .route(
                "/agents/{id}/versions/{version}/restore",
                post(routes::restore_agent_version),
            )
            .route(
                "/agents/{id}/shares",
                get(routes::list_agent_shares).post(routes::create_agent_share),
            )
            .route(
                "/agent-shares/{id}",
                get(routes::public_agent_share).delete(routes::revoke_agent_share),
            )
            .route(
                "/agent-shares/{token}/json",
                get(routes::public_agent_share_json),
            )
            .route(
                "/agent-shares/{token}/install",
                post(routes::install_agent_share),
            )
            .route("/agent-templates", get(routes::list_agent_templates))
            .route(
                "/agent-templates/{id}/install",
                post(routes::install_agent_template),
            )
            .route(
                "/environments",
                get(routes::list_environment_profiles).post(routes::create_environment_profile),
            )
            .route(
                "/environments/{id}",
                get(routes::get_environment_profile)
                    .patch(routes::update_environment_profile)
                    .delete(routes::delete_environment_profile),
            )
            .route(
                "/computers",
                get(routes::list_computers).post(routes::create_computer),
            )
            .route(
                "/computers/{id}",
                get(routes::get_computer).delete(routes::delete_computer),
            )
            .route("/computers/{id}/terminal", get(routes::computer_terminal))
            .route("/computers/{id}/stream", get(routes::computer_stream))
            .route(
                "/computers/{id}/desktop",
                get(routes::computer_desktop_page),
            )
            .route("/computers/{id}/exec", post(routes::computer_exec))
            .route("/computers/{id}/browser", post(routes::computer_browser))
            .route("/computers/{id}/fs", get(routes::computer_fs_list))
            .route("/computers/{id}/fs/read", get(routes::computer_fs_read))
            .route("/computers/{id}/fs/write", put(routes::computer_fs_write));
    }

    let router = router
        .layer(Extension(auth))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        // The clients are native and web builds served from another origin.
        .layer(CorsLayer::permissive())
        .layer(SetResponseHeaderLayer::overriding(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self' https: wss:; worker-src 'self' blob:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
            ),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            scope_request_actor,
        ))
        .with_state(state);

    if let Ok(directory) = std::env::var("LANTING_WEB_DIR") {
        let directory = directory.trim();
        if !directory.is_empty() {
            let index = format!("{}/index.html", directory.trim_end_matches('/'));
            return router.fallback_service(
                ServeDir::new(directory).not_found_service(ServeFile::new(index)),
            );
        }
    }
    router
}

#[cfg(test)]
mod tests;
