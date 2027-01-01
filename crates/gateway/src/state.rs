//! Gateway state and its storage seam.
//!
//! [`AppState`] carries everything the handlers need: the storage [`Backend`],
//! the dev [`AuthState`], an optional Redis client (used to wake up SSE
//! streams), the cancellation registry shared with the workers and the daily
//! run [`Quota`].
//!
//! [`Backend`] is the seam between the handlers and PostgreSQL. The production
//! implementation, [`PgBackend`], opens a tenant transaction carrying the
//! authenticated principal when one is in request scope, so tenant and project
//! RLS apply to every statement. The trait exists so the HTTP surface —
//! including the SSE replay path — can be tested without a database.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use ipnet::IpNet;
use lanting_agent::{CancelRegistry, Quota};
use lanting_auth::{
    AccessTokenResolver, AuthError, AuthState, AuthenticatedIdentity, Principal, PrincipalResolver,
    SERVICE_ACCOUNT_TOKEN_PREFIX, SESSION_TOKEN_PREFIX,
};
use lanting_computer::{
    ComputerError, ComputerManager, ComputerState, CreateComputer, PgComputerStore,
    max_computers_per_space_from_env, runtime_from_env,
};
use lanting_knowledge::S3Store;
use lanting_mcp::oauth::{self, AuthorizationServerMetadata, StoredOAuth, TokenResponse};
use lanting_mcp::{HttpMcpClient, McpClient, StdioMcpClient};
use lanting_model_resolver::{ModelResolutionError, ModelResolver};
use lanting_provider::{
    EmbedRequest, ModelProvider, ModelRole, SpeechRequest as ProviderSpeechRequest,
    TranscriptionRequest as ProviderTranscriptionRequest,
};
use lanting_store::crypto::{Cipher, CryptoError};
use lanting_store::{
    AgentId, AgentListingId, AgentListingRow, ApprovalId, ApprovalStatus, ArtifactCommentRow,
    AuditWebhookRow, ChunkId, CitationRow, CollectionId, ComputerId, ComputerRow, DocumentId,
    DocumentStatus, EventRow, InvitationRow, McpServerId, McpServerRow, MembershipRow, SkillId,
    SkillRow, SpaceSettingsRow, Store, StoreError, TenantTx, UserFileId, UserFileRow,
    WorkspaceDomainRow, WorkspacePluginRow,
    agent_actions::{
        self, AgentActionAuthType, AgentActionParameter, NewAgentActionOAuthState,
        StoredAgentAction,
    },
    agent_shares,
    agent_store::{self, AgentListingFilter, AgentListingSort},
    agents, approvals, artifact_comments, artifact_exports, artifact_shares, artifacts, audit,
    audit_webhooks, builder_profiles, collections, compliance, computers, credentials, documents,
    environment_profiles, environment_secrets, events, feedback, file_exports, github_connections,
    gitlab_connections, goals, group_chat, hooks, identities, integrations, invitations,
    local_auth, locked_chat, media, memberships, memories, messages, notifications, pats, plans,
    project_members, project_shares, projects, prompts, public_profiles, pulse, runs, saml,
    schedule, scim_users, service_accounts, session_drafts, sessions, shares, sites, spaces,
    task_shares, task_webhooks, tasks, usage, user_files, users, workspace_domains,
};
pub use lanting_store::{SamlAuthCodeRow, SamlAuthRequestRow};
use lanting_types::{
    Message, MessageId, Part, ProjectId, Role, RunId, RunStatus, SessionId, SpaceId, TenantId,
    UserId,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agent_builder::{
    AgentDraftError, AgentDraftView, draft_agent_with_provider, normalize_agent_description,
    normalize_agent_draft_model,
};
use crate::agent_oauth::{
    AgentActionOAuthCompletion, AgentActionOAuthError, AgentActionOAuthStart,
};
use crate::builder_profile::{
    BuilderDomainVerifier, HttpBuilderDomainVerifier, verification_record, verification_value,
};
use crate::collab::CollabHub;
use crate::computer_ops::{ComputerOps, HttpComputerOps};
use crate::github::{
    GitHubConnectionError, GitHubConnectionView, fetch_github_profile, github_api_url_from_env,
    normalize_github_base_url,
};
use crate::gitlab::{
    GitLabConnectionError, GitLabConnectionView, fetch_gitlab_profile, gitlab_api_url_from_env,
    normalize_gitlab_base_url,
};
use crate::mcp_app::McpAppCallError;
use crate::mcp_oauth::{McpOAuthCompletion, McpOAuthError, McpOAuthStart, McpOAuthStartInput};
use crate::predictions::{
    PredictionError, PredictionView, predict_with_provider, prediction_transcript,
};
use crate::rate_limit::RateLimiter;
use crate::speech::{AudioTranscriptionInput, SpeechClip, SpeechError, SpeechInput};
use crate::terminal::{DEFAULT_STREAM_URL, ENV_STREAM_URL, TerminalConnector, WsTerminalConnector};
use crate::video::{FfmpegVideoProcessor, VideoProcessor};

tokio::task_local! {
    static REQUEST_ACTOR: Principal;
    static REQUEST_LOCKED_CHAT_UNLOCK_HASH: Option<String>;
}

/// Runs a request future with the authenticated principal available to
/// [`PgBackend`] transactions for project access control.
pub async fn scope_actor<F, T>(principal: Principal, future: F) -> T
where
    F: std::future::Future<Output = T>,
{
    REQUEST_ACTOR.scope(principal, future).await
}

/// Installs the hashed locked-chat unlock token for the current request.
pub async fn scope_locked_chat_unlock<F, T>(unlock_hash: Option<String>, future: F) -> T
where
    F: std::future::Future<Output = T>,
{
    REQUEST_LOCKED_CHAT_UNLOCK_HASH
        .scope(unlock_hash, future)
        .await
}

pub(crate) fn current_actor() -> Option<Principal> {
    REQUEST_ACTOR.try_with(|principal| *principal).ok()
}

pub(crate) fn current_locked_chat_unlock_hash() -> Option<String> {
    REQUEST_LOCKED_CHAT_UNLOCK_HASH
        .try_with(Clone::clone)
        .ok()
        .flatten()
}

fn locked_chat_pin_view(status: locked_chat::LockedChatPinStatus) -> LockedChatPinView {
    LockedChatPinView {
        configured: status.configured,
        locked_until: status.locked_until,
        attempts_remaining: status.attempts_remaining,
    }
}

fn require_valid_locked_chat_pin(
    result: locked_chat::VerifyPinResult,
) -> Result<(), LockedChatError> {
    match result {
        locked_chat::VerifyPinResult::Valid => Ok(()),
        locked_chat::VerifyPinResult::Invalid => Err(LockedChatError::InvalidPin),
        locked_chat::VerifyPinResult::Locked(until) => Err(LockedChatError::Throttled(until)),
        locked_chat::VerifyPinResult::NotConfigured => Err(LockedChatError::PinNotConfigured),
    }
}

/// The model runs are created against when the caller does not choose one.
///
/// `POST /sessions/{id}/runs` accepts a per-run model override, and sessions
/// inside a project inherit that project's `default_model`. The worker resolves
/// the provider and BYOK credential from the selected model for each run.
pub const DEFAULT_MODEL: &str = "mock-model";

/// Supported categories in the public Agent Store.
pub const AGENT_STORE_CATEGORIES: [&str; 9] = [
    "productivity",
    "writing",
    "research",
    "programming",
    "education",
    "lifestyle",
    "data",
    "sales",
    "other",
];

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
    /// Whether this is a temporary chat hidden from history.
    pub temporary: bool,
    /// Whether this is a shared group conversation.
    pub group_chat: bool,
    /// Project the session belongs to, when it belongs to one.
    pub project_id: Option<ProjectId>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// Whether the caller has configured a locked-chat PIN.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedChatPinView {
    /// Whether a PIN is configured.
    pub configured: bool,
    /// Temporary lockout deadline after repeated failures.
    pub locked_until: Option<DateTime<Utc>>,
    /// Attempts remaining before the next lockout.
    pub attempts_remaining: i32,
}

/// One short-lived locked-chat unlock grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedChatUnlockView {
    /// Plaintext bearer token returned once.
    pub token: String,
    /// Expiration timestamp.
    pub expires_at: DateTime<Utc>,
}

/// Locked-chat PIN failures that need stable API responses.
#[derive(Debug, thiserror::Error)]
pub enum LockedChatError {
    /// Underlying persistence failure.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// No PIN has been configured.
    #[error("locked chat PIN is not configured")]
    PinNotConfigured,
    /// A current PIN is required to rotate or remove an existing PIN.
    #[error("current locked chat PIN is required")]
    CurrentPinRequired,
    /// The supplied PIN does not match.
    #[error("invalid locked chat PIN")]
    InvalidPin,
    /// Repeated failures temporarily blocked verification.
    #[error("locked chat PIN is temporarily throttled until {0}")]
    Throttled(DateTime<Utc>),
}

/// One user's private composer draft for a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDraftView {
    /// Session the draft belongs to.
    pub session_id: SessionId,
    /// Unsent composer text; empty when no draft is stored.
    pub text: String,
    /// Last save timestamp, absent when no draft is stored.
    pub updated_at: Option<DateTime<Utc>>,
}

/// Fields required to create a session.
#[derive(Clone, Debug)]
pub struct CreateSessionInput<'a> {
    /// Title shown in the sidebar.
    pub title: &'a str,
    /// Optional project the session belongs to.
    pub project_id: Option<ProjectId>,
    /// Temporary chats are hidden from history and excluded from memory.
    pub temporary: bool,
    /// Whether this is a shared group conversation.
    pub group_chat: bool,
    /// Space members to add to a group conversation.
    pub participant_user_ids: &'a [UserId],
    /// User creating the session.
    pub created_by_user_id: UserId,
}

/// One session of a branch family (the root or a hidden branch).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionFamilyView {
    /// Session identifier.
    pub id: SessionId,
    /// Title shown in the sidebar.
    pub title: String,
    /// Root conversation this branch belongs to; `None` for the root itself.
    pub parent_session_id: Option<SessionId>,
    /// Message that was replaced at the branch point.
    pub branch_point_message_id: Option<MessageId>,
    /// Number of copied messages before the replacement.
    pub branch_point_index: Option<i32>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// One participant of a group conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionParticipantView {
    /// User identifier.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Email address.
    pub email: String,
    /// `owner` or `member`.
    pub role: String,
}

/// Author attribution of one persisted message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAuthorView {
    /// Message identifier.
    pub message_id: MessageId,
    /// User who authored the message.
    pub user_id: UserId,
}

/// One user-authored turn in a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurnView {
    /// One-based turn number in the session.
    pub number: i64,
    /// User message that starts the turn.
    pub message_id: MessageId,
    /// Short plain-text preview of the user message.
    pub preview: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// A page of session turns plus the session-wide turn count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurnPageView {
    /// Number of user-authored turns in the session.
    pub total: i64,
    /// Newest requested page, ordered oldest-first within the page.
    pub turns: Vec<SessionTurnView>,
}

/// Last message a group participant has marked as read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReadCursorView {
    /// User whose read position is recorded.
    pub user_id: UserId,
    /// Latest message read by that participant.
    pub last_read_message_id: MessageId,
    /// Time the read position last advanced.
    pub read_at: DateTime<Utc>,
}

/// One item in a Pulse digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PulseItemView {
    /// `session`, `memory`, `task` or `tip`.
    pub kind: String,
    /// Item title.
    pub title: String,
    /// Supporting detail.
    pub detail: String,
    /// Optional client link target (`session:<id>` or `task:<id>`).
    pub link: Option<String>,
}

/// A personalized Pulse digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PulseDigestView {
    /// Digest identifier.
    pub id: Uuid,
    /// Digest title.
    pub title: String,
    /// Short summary.
    pub summary: String,
    /// Structured items.
    pub items: Vec<PulseItemView>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// When marked read.
    pub read_at: Option<DateTime<Utc>>,
}

/// One in-app notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationView {
    /// Notification identifier.
    pub id: Uuid,
    /// Notification kind.
    pub kind: String,
    /// Short title.
    pub title: String,
    /// Body text.
    pub body: String,
    /// Optional client link.
    pub link: Option<String>,
    /// When marked read.
    pub read_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// One session and its full transcript, used by the export endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionExportData {
    /// Session metadata.
    pub session: SessionView,
    /// Every message in chronological order.
    pub messages: Vec<Message>,
}

/// One message in a compliance export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComplianceMessageView {
    /// Message identifier.
    pub id: MessageId,
    /// Author role.
    pub role: Role,
    /// Ordered content parts, including tool and attachment content.
    pub parts: Vec<Part>,
    /// Producing run, when applicable.
    pub run_id: Option<RunId>,
    /// Local author identifier, when known.
    pub created_by_user_id: Option<UserId>,
    /// Author email, when the account still exists.
    pub created_by_email: Option<String>,
    /// Author display name, when the account still exists.
    pub created_by_display_name: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// One conversation in a compliance search or export.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComplianceConversationView {
    /// Session identifier.
    pub id: SessionId,
    /// Conversation title.
    pub title: String,
    /// Project the conversation belongs to.
    pub project_id: Option<ProjectId>,
    /// Whether this is a temporary conversation.
    pub temporary: bool,
    /// Whether this is a group conversation.
    pub group_chat: bool,
    /// Whether this is a hidden branch.
    pub branched: bool,
    /// Creator identifier.
    pub created_by_user_id: Option<UserId>,
    /// Creator email.
    pub created_by_email: Option<String>,
    /// Creator display name.
    pub created_by_display_name: Option<String>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
    /// Full chronological transcript.
    pub messages: Vec<ComplianceMessageView>,
}

/// Filters echoed by a compliance result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ComplianceFilterView {
    /// Keyword query.
    pub query: Option<String>,
    /// Inclusive lower bound.
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound.
    pub to: Option<DateTime<Utc>>,
    /// Creator or message author.
    pub user_id: Option<UserId>,
    /// Exact conversation identifier.
    pub session_id: Option<SessionId>,
}

/// A workspace compliance search result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComplianceExportView {
    /// Time the result was assembled.
    pub exported_at: DateTime<Utc>,
    /// Workspace tenant.
    pub tenant_id: TenantId,
    /// Searched space.
    pub space_id: SpaceId,
    /// Whether legal hold was active while the export ran.
    pub legal_hold: bool,
    /// Filters applied to the search.
    pub filters: ComplianceFilterView,
    /// Number of matching conversations.
    pub total_results: usize,
    /// Matching conversations and complete transcripts.
    pub conversations: Vec<ComplianceConversationView>,
}

/// Internal filters accepted by the compliance backend.
#[derive(Clone, Debug, Default)]
pub struct ComplianceSearchFilter {
    /// Keyword query.
    pub query: Option<String>,
    /// Inclusive lower bound.
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound.
    pub to: Option<DateTime<Utc>>,
    /// Creator or message author.
    pub user_id: Option<UserId>,
    /// Exact conversation identifier.
    pub session_id: Option<SessionId>,
    /// Maximum conversations.
    pub limit: i64,
}

/// A newly forked conversation and the run started in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionBranchView {
    /// Newly created session.
    pub session: SessionView,
    /// Queued run in the new session.
    pub run: RunView,
}

/// One user's feedback for a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageFeedbackView {
    /// Rated message.
    pub message_id: MessageId,
    /// `up` or `down`.
    pub rating: String,
    /// Optional explanation.
    pub reason: String,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Metadata of a read-only session share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Shared session.
    pub session_id: SessionId,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A share plus the one-time plaintext token returned at creation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedSessionShareView {
    /// Share metadata.
    pub share: SessionShareView,
    /// Plaintext bearer token; only returned once.
    pub token: String,
    /// Relative public path.
    pub path: String,
}

/// One message in a public read-only transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicShareMessage {
    /// `user` or `assistant`.
    pub role: String,
    /// Visible text only; reasoning and tool traffic are excluded.
    pub text: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Public, privacy-filtered transcript behind a share token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSessionShareView {
    /// Session title.
    pub title: String,
    /// Session creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Visible user/assistant messages.
    pub messages: Vec<PublicShareMessage>,
}

/// A user-created scheduled prompt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduledTaskView {
    /// Task identifier.
    pub id: Uuid,
    /// Human-readable name.
    pub name: String,
    /// Prompt sent on each execution.
    pub prompt: String,
    /// Optional model override.
    pub model: Option<String>,
    /// Optional project for new sessions.
    pub project_id: Option<ProjectId>,
    /// Optional existing session to append runs to.
    pub session_id: Option<SessionId>,
    /// Optional Agent bound to connector-triggered runs.
    pub agent_id: Option<AgentId>,
    /// Recurrence interval in minutes for interval schedules.
    pub interval_minutes: Option<i32>,
    /// Schedule kind.
    pub schedule_kind: String,
    /// `task` for scheduled prompts, `connector` for custom data sources.
    pub source_kind: String,
    /// IANA timezone.
    pub timezone: String,
    /// Local wall-clock time in `HH:MM` format.
    pub run_time: Option<String>,
    /// ISO weekdays for weekly schedules.
    pub weekdays: Vec<u8>,
    /// Day of month for monthly schedules.
    pub day_of_month: Option<u8>,
    /// Absolute run time for one-time schedules.
    pub run_at: Option<DateTime<Utc>>,
    /// Whether the task is active.
    pub enabled: bool,
    /// Last execution time.
    pub last_run_at: Option<DateTime<Utc>>,
    /// Next due time.
    pub next_run_at: Option<DateTime<Utc>>,
    /// Run created by the latest execution.
    pub last_run_id: Option<RunId>,
    /// Whether an active webhook URL is configured for this task.
    pub webhook_configured: bool,
    /// Most recent webhook trigger, when one has occurred.
    pub webhook_last_triggered_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Metadata for one task webhook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWebhookView {
    /// Task triggered by the webhook.
    pub task_id: Uuid,
    /// Whether an active webhook URL exists.
    pub configured: bool,
    /// Creation timestamp of the active webhook.
    pub created_at: Option<DateTime<Utc>>,
    /// Most recent accepted trigger.
    pub last_triggered_at: Option<DateTime<Utc>>,
}

/// A task webhook plus its one-time plaintext bearer token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedTaskWebhookView {
    /// Webhook metadata.
    pub webhook: TaskWebhookView,
    /// Plaintext bearer token; returned only once.
    pub token: String,
    /// Relative public webhook path.
    pub path: String,
}

/// Metadata of a revocable public task share link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Shared task.
    pub task_id: Uuid,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A task share plus its one-time plaintext token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedTaskShareView {
    /// Share metadata.
    pub share: TaskShareView,
    /// Plaintext bearer token; returned only once.
    pub token: String,
    /// Relative public path.
    pub path: String,
}

/// A privacy-filtered public snapshot of a scheduled task template.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublicTaskShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Task name.
    pub name: String,
    /// Prompt sent on each execution.
    pub prompt: String,
    /// Optional model override.
    pub model: Option<String>,
    /// Schedule kind.
    pub schedule_kind: String,
    /// Recurrence interval in minutes.
    pub interval_minutes: Option<i32>,
    /// IANA timezone.
    pub timezone: String,
    /// Local wall-clock time in `HH:MM` format.
    pub run_time: Option<String>,
    /// ISO weekdays for weekly schedules.
    pub weekdays: Vec<u8>,
    /// Monthly day.
    pub day_of_month: Option<u8>,
    /// Absolute one-time run instant.
    pub run_at: Option<DateTime<Utc>>,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Fields required to create a scheduled task.
#[derive(Clone, Debug)]
pub struct NewTaskInput {
    /// Human-readable name.
    pub name: String,
    /// Prompt sent on each execution.
    pub prompt: String,
    /// Optional model override.
    pub model: Option<String>,
    /// Optional project.
    pub project_id: Option<ProjectId>,
    /// Optional existing session.
    pub session_id: Option<SessionId>,
    /// Optional Agent bound to connector-triggered runs.
    pub agent_id: Option<AgentId>,
    /// Schedule kind.
    pub schedule_kind: String,
    /// `task` or `connector`.
    pub source_kind: String,
    /// Recurrence interval in minutes.
    pub interval_minutes: Option<i32>,
    /// IANA timezone.
    pub timezone: String,
    /// Local run time.
    pub run_time: Option<NaiveTime>,
    /// Weekly ISO weekdays.
    pub weekdays: Vec<u8>,
    /// Monthly day.
    pub day_of_month: Option<u8>,
    /// One-time absolute instant.
    pub run_at: Option<DateTime<Utc>>,
    /// Whether the task is active.
    pub enabled: bool,
}

/// Partial update of a scheduled task.
#[derive(Clone, Debug, Default)]
pub struct TaskPatch {
    /// New name.
    pub name: Option<String>,
    /// New prompt.
    pub prompt: Option<String>,
    /// New model; `Some(None)` clears it.
    pub model: Option<Option<String>>,
    /// New Agent binding; `Some(None)` clears it.
    pub agent_id: Option<Option<AgentId>>,
    /// New schedule kind.
    pub schedule_kind: Option<String>,
    /// New interval.
    pub interval_minutes: Option<i32>,
    /// New timezone.
    pub timezone: Option<String>,
    /// New local run time.
    pub run_time: Option<NaiveTime>,
    /// New weekly weekdays.
    pub weekdays: Option<Vec<u8>>,
    /// New monthly day.
    pub day_of_month: Option<u8>,
    /// New one-time instant.
    pub run_at: Option<DateTime<Utc>>,
    /// New enabled flag.
    pub enabled: Option<bool>,
}

/// A persistent editable canvas artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactView {
    /// Artifact identifier.
    pub id: Uuid,
    /// Session containing the artifact.
    pub session_id: SessionId,
    /// Run that created or updated it.
    pub run_id: Option<RunId>,
    /// Source message, when saved from chat.
    pub message_id: Option<MessageId>,
    /// Display title.
    pub title: String,
    /// `document`, `code` or `presentation`.
    pub kind: String,
    /// Language or syntax hint.
    pub language: String,
    /// Editable content.
    pub content: String,
    /// Monotonic version number.
    pub version: i32,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Management metadata for a Site published from a Canvas artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteView {
    /// Site identifier.
    pub id: Uuid,
    /// Source Canvas artifact.
    pub artifact_id: Uuid,
    /// Public URL slug.
    pub slug: String,
    /// Published title.
    pub title: String,
    /// Published description.
    pub description: String,
    /// Source artifact kind.
    pub kind: String,
    /// Source artifact language.
    pub language: String,
    /// Source artifact version at publish time.
    pub artifact_version: i32,
    /// Relative public path.
    pub path: String,
    /// Last publish timestamp.
    pub published_at: DateTime<Utc>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Public snapshot of a published Site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSiteView {
    /// Site identifier.
    pub id: Uuid,
    /// Public URL slug.
    pub slug: String,
    /// Published title.
    pub title: String,
    /// Published description.
    pub description: String,
    /// Source artifact kind.
    pub kind: String,
    /// Source artifact language.
    pub language: String,
    /// Source artifact version at publish time.
    pub artifact_version: i32,
    /// Published content snapshot.
    pub content: String,
    /// Last publish timestamp.
    pub published_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// A collaborative comment on a canvas artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactCommentView {
    /// Comment identifier.
    pub id: Uuid,
    /// Artifact being discussed.
    pub artifact_id: Uuid,
    /// Author identifier.
    pub user_id: UserId,
    /// Author display name.
    pub author_name: String,
    /// Comment body.
    pub body: String,
    /// Whether the comment is resolved.
    pub resolved: bool,
    /// User who resolved the comment.
    pub resolved_by_user_id: Option<UserId>,
    /// Resolution timestamp.
    pub resolved_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Fields required to create an artifact from the client.
#[derive(Clone, Debug)]
pub struct NewArtifactInput {
    /// Display title.
    pub title: String,
    /// `document`, `code` or `presentation`.
    pub kind: String,
    /// Language or syntax hint.
    pub language: String,
    /// Initial content.
    pub content: String,
    /// Source message.
    pub message_id: Option<MessageId>,
}

/// Fields required to publish or update a Site from an artifact.
#[derive(Clone, Debug)]
pub struct PublishSiteInput<'a> {
    /// Source Canvas artifact.
    pub artifact_id: Uuid,
    /// Public URL slug.
    pub slug: &'a str,
    /// Optional title override.
    pub title: Option<&'a str>,
    /// Optional description.
    pub description: Option<&'a str>,
}

/// Partial update of an artifact.
#[derive(Clone, Debug, Default)]
pub struct ArtifactPatch {
    /// New title.
    pub title: Option<String>,
    /// New language hint.
    pub language: Option<String>,
    /// New content.
    pub content: Option<String>,
    /// User performing the update, when known.
    pub user_id: Option<UserId>,
}

/// Input for minting one short-lived Canvas download ticket.
#[derive(Clone, Debug)]
pub struct ArtifactExportInput<'a> {
    /// User requesting the download.
    pub user_id: UserId,
    /// Artifact being exported.
    pub artifact_id: Uuid,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: &'a str,
    /// `original` or `json`.
    pub format: &'a str,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// One stored revision of an artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactVersionView {
    /// Monotonic version number.
    pub version: i32,
    /// Title at this revision.
    pub title: String,
    /// Language or syntax hint at this revision.
    pub language: String,
    /// Content at this revision.
    pub content: String,
    /// User who produced this revision, when known.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Metadata of a revocable Canvas artifact share link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Shared artifact.
    pub artifact_id: Uuid,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// An artifact share plus its one-time plaintext token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedArtifactShareView {
    /// Share metadata.
    pub share: ArtifactShareView,
    /// Plaintext bearer token; returned only once.
    pub token: String,
    /// Relative public path.
    pub path: String,
}

/// A short-lived download ticket for a Canvas artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactExportView {
    /// Artifact being downloaded.
    pub artifact_id: Uuid,
    /// `original` or `json`.
    pub format: String,
    /// Suggested download filename.
    pub filename: String,
    /// Response content type.
    pub mime: String,
    /// Relative bearer download path.
    pub path: String,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// Resolved public artifact download payload.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactExportDownloadView {
    /// Artifact snapshot at download time.
    pub artifact: ArtifactView,
    /// `original` or `json`.
    pub format: String,
}

/// Input for minting one short-lived personal file download ticket.
#[derive(Clone, Debug)]
pub struct FileExportInput<'a> {
    /// User requesting the download.
    pub user_id: UserId,
    /// Personal file being exported.
    pub file_id: UserFileId,
    /// SHA-256 hex digest of the bearer token.
    pub token_hash: &'a str,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// A short-lived download ticket for a personal file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileExportView {
    /// File being downloaded.
    pub file_id: UserFileId,
    /// Suggested download filename.
    pub filename: String,
    /// Response content type.
    pub mime: String,
    /// Relative bearer download path.
    pub path: String,
    /// Ticket expiration.
    pub expires_at: DateTime<Utc>,
}

/// Resolved personal file download metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct FileExportDownloadView {
    /// File metadata at download time.
    pub file: UserFileView,
}

/// Input for completing one verified SAML assertion atomically.
#[derive(Clone, Debug)]
pub struct SamlLoginCompletion {
    /// Tenant selected for the login.
    pub tenant_id: TenantId,
    /// Bound identity issuer.
    pub issuer: String,
    /// SAML NameID subject.
    pub subject: String,
    /// Verified email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Assertion id retained for replay protection.
    pub assertion_id: String,
    /// End of the assertion replay window.
    pub replay_until: DateTime<Utc>,
    /// SHA-256 digest of the one-time authorization code.
    pub code_hash: String,
    /// Client callback URL.
    pub redirect_uri: String,
    /// Opaque client-side state.
    pub client_state: String,
    /// Authorization-code expiration.
    pub code_expires_at: DateTime<Utc>,
}

/// Input for persisting one pending SAML login request.
#[derive(Clone, Debug)]
pub struct SamlAuthRequestInput {
    /// Tenant used to scope the transaction.
    pub tenant_id: TenantId,
    /// Opaque RelayState value.
    pub relay_state: String,
    /// AuthnRequest id.
    pub request_id: String,
    /// Client callback URL.
    pub redirect_uri: String,
    /// Opaque client-side state.
    pub client_state: String,
    /// Request expiration.
    pub expires_at: DateTime<Utc>,
}

/// Public, read-only representation of a shared Canvas artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicArtifactShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Artifact title.
    pub title: String,
    /// `document` or `code`.
    pub kind: String,
    /// Language or syntax hint.
    pub language: String,
    /// Artifact content.
    pub content: String,
    /// Published artifact version.
    pub version: i32,
    /// Optional link expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Publication timestamp.
    pub created_at: DateTime<Utc>,
}

/// Result of importing a shared Canvas artifact into a new local session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportedArtifactShareView {
    /// New session created for the imported artifact.
    pub session: SessionView,
    /// Editable copy of the shared artifact.
    pub artifact: ArtifactView,
}

/// One collaborative edit sent over the artifact WebSocket.
#[derive(Clone, Debug, Default)]
pub struct ArtifactCollabEdit {
    /// Version the client based its text on.
    pub base_version: i32,
    /// New title, when changed.
    pub title: Option<String>,
    /// New language hint, when changed.
    pub language: Option<String>,
    /// New content, when changed.
    pub content: Option<String>,
}

/// Outcome of applying a collaborative edit.
#[derive(Clone, Debug)]
pub struct ArtifactCollabResult {
    /// Artifact after the edit.
    pub artifact: ArtifactView,
    /// Existing edits replaced because the incoming edit overlapped them.
    pub overlapping: usize,
}

/// Options for starting a top-level run.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    /// Explicit model override.
    pub model: Option<String>,
    /// Custom agent (GPT) to run as.
    pub agent_id: Option<AgentId>,
    /// Extra budget/options merged into the run budget (e.g. reasoning effort).
    pub budget: Option<serde_json::Value>,
    /// User starting the run, recorded as the author of the user message.
    pub actor_user_id: Option<UserId>,
}

/// One editable plan step accepted by the HTTP API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStepInputView {
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub completion_criteria: String,
    #[serde(default)]
    pub checkpoint: bool,
}

/// Complete editable content of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanInputView {
    pub title: String,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub assumptions: Vec<String>,
    pub steps: Vec<PlanStepInputView>,
}

/// A plan step as returned to the client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStepView {
    pub id: Uuid,
    pub position: i32,
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
}

/// A plan and its ordered steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanView {
    pub id: Uuid,
    pub session_id: SessionId,
    pub source_run_id: Option<RunId>,
    pub title: String,
    pub objective: String,
    pub assumptions: Vec<String>,
    pub status: String,
    pub version: i32,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub steps: Vec<PlanStepView>,
}

/// One proposed goal step accepted by the editor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalStepInputView {
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub completion_criteria: String,
    #[serde(default)]
    pub checkpoint: bool,
}

/// Complete content of a proposed goal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalInputView {
    pub title: String,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub completion_criteria: String,
    pub steps: Vec<GoalStepInputView>,
}

/// A goal step with durable status and evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoalStepView {
    pub id: Uuid,
    pub position: i32,
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
    pub status: String,
    pub evidence: serde_json::Value,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// One append-only goal activity entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoalEventView {
    pub id: i64,
    pub actor_user_id: Option<UserId>,
    pub kind: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// A durable goal and its current execution state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GoalView {
    pub id: Uuid,
    pub session_id: SessionId,
    pub source_plan_id: Option<Uuid>,
    pub title: String,
    pub objective: String,
    pub completion_criteria: String,
    pub status: String,
    pub pause_reason: Option<String>,
    pub acting_user_id: Option<UserId>,
    pub active_run_id: Option<RunId>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub steps: Vec<GoalStepView>,
    pub events: Vec<GoalEventView>,
}

/// Result of atomically confirming a plan and starting its first goal run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanGoalView {
    pub plan: PlanView,
    pub goal: GoalView,
}

/// One generated media item in the space library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaItemView {
    /// Media identifier.
    pub id: Uuid,
    /// `image`, `video` or `audio`.
    pub kind: String,
    /// MIME type of the stored bytes.
    pub mime: String,
    /// Size of the stored bytes.
    pub byte_size: i32,
    /// Session that generated the media, when known.
    pub session_id: Option<SessionId>,
    /// Run that generated the media, when known.
    pub run_id: Option<RunId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Fresh token-scoped URL (`/media/<token>`).
    pub url: String,
}

/// One saved prompt in the caller's prompt library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptView {
    /// Prompt identifier.
    pub id: Uuid,
    /// Short title.
    pub title: String,
    /// Prompt body inserted into the composer.
    pub body: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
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
    /// Optional shared repository URL associated with the project.
    pub repository_url: Option<String>,
    /// `space` or `private`.
    pub visibility: String,
    /// User who created the project, when known.
    pub created_by_user_id: Option<UserId>,
    /// Caller's effective role: `owner`, `editor` or `viewer`.
    pub role: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// One collaborator or owner of a Project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMemberView {
    /// User identifier.
    pub user_id: UserId,
    /// Email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// `owner`, `editor` or `viewer`.
    pub role: String,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Metadata of a revocable Project share link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Shared Project.
    pub project_id: ProjectId,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A Project share plus its one-time plaintext token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedProjectShareView {
    /// Share metadata.
    pub share: ProjectShareView,
    /// Plaintext bearer token; returned only once.
    pub token: String,
    /// Relative public path.
    pub path: String,
}

/// Public, privacy-filtered snapshot of a shared Project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicProjectShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Project name.
    pub name: String,
    /// Project instructions used when importing the template.
    pub instructions: String,
    /// Optional default model.
    pub default_model: Option<String>,
    /// Titles of non-temporary root sessions; message bodies are omitted.
    pub session_titles: Vec<String>,
    /// Project document names; file contents are omitted.
    pub file_names: Vec<String>,
    /// Optional link expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Publication timestamp.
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

/// Usage totals for one model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageModelView {
    pub provider: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub runs: i64,
}

/// Usage totals for one UTC day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageDayView {
    pub date: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub runs: i64,
}

/// Usage totals attributed to one session creator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMemberView {
    pub user_id: Option<UserId>,
    pub display_name: String,
    pub email: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub runs: i64,
}

/// Usage breakdown returned by `GET /usage/breakdown`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBreakdownView {
    pub total: UsageView,
    pub by_model: Vec<UsageModelView>,
    pub by_day: Vec<UsageDayView>,
    pub by_member: Vec<UsageMemberView>,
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
    /// Upstream API endpoint used with this credential.
    pub base_url: String,
    /// Human readable label chosen by the user.
    pub label: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// A model advertised to clients, optionally backed by a model configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelView {
    /// Model identifier as sent upstream.
    pub id: String,
    /// Provider name or configuration provider.
    pub provider: String,
    /// Human readable label.
    pub display_name: String,
    /// Capabilities reported for this model.
    pub capabilities: lanting_provider::ModelCapabilities,
    /// Selector sent by clients for configured models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// `builtin`, `team`, or `personal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Configuration id for configured models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_id: Option<Uuid>,
    /// Configuration name for configured models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_name: Option<String>,
    /// Platform credential that supplies a built-in provider model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<Uuid>,
}

impl From<lanting_provider::ModelInfo> for ModelView {
    fn from(model: lanting_provider::ModelInfo) -> Self {
        Self {
            id: model.id,
            provider: model.provider,
            display_name: model.display_name,
            capabilities: model.capabilities,
            selector: None,
            source: Some("builtin".to_owned()),
            config_id: None,
            config_name: None,
            credential_id: None,
        }
    }
}

/// One model inside a stored model configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelConfigModel {
    /// Model identifier sent upstream.
    pub id: String,
    /// Human readable label.
    pub display_name: String,
    /// Capabilities configured for this model.
    pub capabilities: lanting_provider::ModelCapabilities,
    /// Capabilities this entry may serve.
    #[serde(default = "default_model_roles")]
    pub roles: Vec<ModelRole>,
    /// Embedding vector dimension declared by the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_dimension: Option<u32>,
}

fn default_model_roles() -> Vec<ModelRole> {
    vec![ModelRole::Chat]
}

/// A team or personal model configuration as the client sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelConfigView {
    /// Configuration identifier.
    pub id: Uuid,
    /// `team` or `personal`.
    pub scope: String,
    /// Human readable configuration name.
    pub name: String,
    /// Provider adapter name.
    pub provider: String,
    /// Upstream API base URL.
    pub base_url: String,
    /// Configured model metadata.
    pub models: Vec<ModelConfigModel>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Input for creating a model configuration.
#[derive(Clone, Debug)]
pub struct NewModelConfigInput {
    /// `team` or `personal`.
    pub scope: String,
    /// Human readable configuration name.
    pub name: String,
    /// Provider adapter name.
    pub provider: String,
    /// Upstream API base URL.
    pub base_url: String,
    /// Plaintext API token; sealed before storage.
    pub token: String,
    /// Configured model metadata.
    pub models: Vec<ModelConfigModel>,
}

/// Input for updating a model configuration.
#[derive(Clone, Debug)]
pub struct ModelConfigPatchInput {
    /// New configuration name.
    pub name: String,
    /// New provider adapter name.
    pub provider: String,
    /// New upstream API base URL.
    pub base_url: String,
    /// Optional replacement token; `None` keeps the stored token.
    pub token: Option<String>,
    /// New model metadata.
    pub models: Vec<ModelConfigModel>,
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

/// One background activity entry shown in the Activity view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActivityItemView {
    /// Stable item identifier.
    pub id: String,
    /// `run`, `task` or `notification`.
    pub kind: String,
    /// Primary label.
    pub title: String,
    /// Secondary detail.
    pub detail: String,
    /// Lifecycle or read status.
    pub status: String,
    /// Related session.
    pub session_id: Option<SessionId>,
    /// Related run.
    pub run_id: Option<RunId>,
    /// Related scheduled task.
    pub task_id: Option<Uuid>,
    /// Optional client link such as `session:<id>`.
    pub link: Option<String>,
    /// Event time.
    pub occurred_at: DateTime<Utc>,
    /// Next due time for watched tasks.
    pub due_at: Option<DateTime<Utc>>,
}

/// Background activity grouped for the Activity dialog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActivityView {
    /// Runs currently queued, streaming or waiting.
    pub working: Vec<ActivityItemView>,
    /// Recent completed, failed or cancelled runs.
    pub done: Vec<ActivityItemView>,
    /// Enabled scheduled tasks the agent is watching.
    pub watching: Vec<ActivityItemView>,
    /// Recent in-app notifications.
    pub reminders: Vec<ActivityItemView>,
}

/// One node of a run tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunTreeNodeView {
    pub id: RunId,
    pub parent_run_id: Option<RunId>,
    pub session_id: SessionId,
    pub status: RunStatus,
    pub model: String,
    pub budget: serde_json::Value,
    pub error: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// A durable tool approval as the client sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalView {
    /// Approval identifier.
    pub id: ApprovalId,
    /// Run that requested the call.
    pub run_id: RunId,
    /// Tool call identifier.
    pub tool_call_id: String,
    /// Tool name.
    pub tool_name: String,
    /// Tool arguments.
    pub args: serde_json::Value,
    /// Decision state.
    pub status: ApprovalStatus,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Decision timestamp.
    pub decided_at: Option<DateTime<Utc>>,
}

/// A long-term memory as the client sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryView {
    /// Memory identifier.
    pub id: lanting_store::MemoryId,
    /// Scope (`user`, `space`, or `project`).
    pub scope: lanting_store::MemoryScope,
    /// Memory text.
    pub content: String,
    /// Pinned flag.
    pub pinned: bool,
    /// Project scope.
    pub project_id: Option<ProjectId>,
    /// User scope.
    pub user_id: Option<UserId>,
    /// Conversation that produced this memory, when known.
    pub source_session_id: Option<SessionId>,
    /// Message that produced this memory, when known.
    pub source_message_id: Option<MessageId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Fields required to create a memory.
#[derive(Clone, Debug)]
pub struct NewMemoryInput {
    /// Scope.
    pub scope: lanting_store::MemoryScope,
    /// Memory text.
    pub content: String,
    /// Pinned flag.
    pub pinned: bool,
    /// Project scope.
    pub project_id: Option<ProjectId>,
}

/// Partial memory update.
#[derive(Clone, Debug, Default)]
pub struct MemoryPatch {
    /// New content.
    pub content: Option<String>,
    /// New pinned flag.
    pub pinned: Option<bool>,
}

/// An agent definition as the client sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentView {
    /// Agent identifier.
    pub id: AgentId,
    /// Name.
    pub name: String,
    /// Short role label.
    pub role: String,
    /// Public description.
    pub description: String,
    /// System prompt.
    pub system_prompt: String,
    /// Model.
    pub model: String,
    /// Allowed tools.
    pub tools: Vec<String>,
    /// Allowed skills.
    pub skills: Vec<String>,
    /// MCP servers explicitly bound to this Agent.
    pub mcp_server_ids: Vec<McpServerId>,
    /// Budget JSON.
    pub budget: serde_json::Value,
    /// Suggested prompts shown before the first message.
    pub conversation_starters: Vec<String>,
    /// Knowledge collections this agent may search.
    pub knowledge_collection_ids: Vec<CollectionId>,
    /// Custom HTTP Actions with secrets redacted.
    pub actions: Vec<AgentActionView>,
    /// Current immutable revision number.
    pub version: i32,
    /// Enabled flag.
    pub enabled: bool,
    /// `private` or `team`.
    pub visibility: String,
    /// User who created this Agent.
    pub created_by_user_id: Option<UserId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// One immutable revision of an agent definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentVersionView {
    /// Agent identifier.
    pub agent_id: AgentId,
    /// Revision number.
    pub version: i32,
    /// Name at this revision.
    pub name: String,
    /// Role at this revision.
    pub role: String,
    /// Public description at this revision.
    pub description: String,
    /// System prompt at this revision.
    pub system_prompt: String,
    /// Model at this revision.
    pub model: String,
    /// Allowed tools at this revision.
    pub tools: Vec<String>,
    /// Allowed skills at this revision.
    pub skills: Vec<String>,
    /// MCP servers bound at this revision.
    pub mcp_server_ids: Vec<McpServerId>,
    /// Budget JSON at this revision.
    pub budget: serde_json::Value,
    /// Conversation starters at this revision.
    pub conversation_starters: Vec<String>,
    /// Attached knowledge collections at this revision.
    pub knowledge_collection_ids: Vec<CollectionId>,
    /// Custom HTTP Actions at this revision, with secrets redacted.
    pub actions: Vec<AgentActionView>,
    /// `private` or `team` at this revision.
    pub visibility: String,
    /// User who produced this revision, when known.
    pub created_by_user_id: Option<UserId>,
    /// Revision timestamp.
    pub created_at: DateTime<Utc>,
}

/// Input definition of one custom HTTP Action.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentActionInput {
    /// Stable operation name.
    pub name: String,
    /// Description shown to the model.
    #[serde(default)]
    pub description: String,
    /// HTTP method.
    pub method: String,
    /// Absolute URL template.
    pub url: String,
    /// Path/query/header parameters.
    #[serde(default)]
    pub parameters: Vec<AgentActionParameter>,
    /// Optional JSON Schema for the request body.
    #[serde(default)]
    pub request_body: Option<serde_json::Value>,
    /// Whether the request body is required.
    #[serde(default)]
    pub request_body_required: bool,
    /// Authentication mode.
    #[serde(default)]
    pub auth_type: AgentActionAuthType,
    /// API-key header or query parameter name.
    #[serde(default)]
    pub auth_name: Option<String>,
    /// `header` or `query` for API-key authentication.
    #[serde(default)]
    pub auth_location: Option<String>,
    /// New plaintext secret; omitted to preserve an existing secret on update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_secret: Option<String>,
    /// Explicitly remove an existing secret.
    #[serde(default)]
    pub clear_auth_secret: bool,
    /// OAuth authorization endpoint.
    #[serde(default)]
    pub oauth_authorization_url: Option<String>,
    /// OAuth token endpoint.
    #[serde(default)]
    pub oauth_token_url: Option<String>,
    /// Registered OAuth client id.
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    /// New plaintext OAuth client secret; omitted to preserve the existing one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_secret: Option<String>,
    /// Scopes requested during OAuth authorization.
    #[serde(default)]
    pub oauth_scopes: Vec<String>,
    /// `default` or `basic` token endpoint client authentication.
    #[serde(default)]
    pub oauth_token_exchange_method: Option<String>,
    /// Explicitly remove an existing OAuth client secret.
    #[serde(default)]
    pub clear_oauth_client_secret: bool,
}

/// Redacted view of one custom HTTP Action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentActionView {
    /// Stable operation name.
    pub name: String,
    /// Description shown to the model.
    pub description: String,
    /// HTTP method.
    pub method: String,
    /// Absolute URL template.
    pub url: String,
    /// Path/query/header parameters.
    pub parameters: Vec<AgentActionParameter>,
    /// Optional JSON Schema for the request body.
    pub request_body: Option<serde_json::Value>,
    /// Whether the request body is required.
    pub request_body_required: bool,
    /// Authentication mode.
    pub auth_type: AgentActionAuthType,
    /// API-key header or query parameter name.
    pub auth_name: Option<String>,
    /// `header` or `query` for API-key authentication.
    pub auth_location: Option<String>,
    /// Whether an encrypted secret is stored.
    pub has_auth_secret: bool,
    /// OAuth authorization endpoint.
    pub oauth_authorization_url: Option<String>,
    /// OAuth token endpoint.
    pub oauth_token_url: Option<String>,
    /// Registered OAuth client id.
    pub oauth_client_id: Option<String>,
    /// Whether an encrypted OAuth client secret is stored.
    pub has_oauth_client_secret: bool,
    /// Scopes requested during OAuth authorization.
    pub oauth_scopes: Vec<String>,
    /// `default` or `basic` token endpoint client authentication.
    pub oauth_token_exchange_method: Option<String>,
    /// Whether the caller currently has a stored grant for this Action.
    pub oauth_connected: bool,
}

/// Public catalog listing of a published Agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentStoreListingView {
    /// Listing identifier.
    pub id: AgentListingId,
    /// Agent name.
    pub name: String,
    /// Agent role.
    pub role: String,
    /// Public description.
    pub description: String,
    /// Creator display name at publication time.
    pub creator_name: String,
    /// Creator website snapshot.
    pub creator_website: Option<String>,
    /// Creator domain snapshot.
    pub creator_domain: Option<String>,
    /// Whether the creator domain was verified at publication time.
    pub creator_domain_verified: bool,
    /// Store category.
    pub category: String,
    /// Searchable tags.
    pub tags: Vec<String>,
    /// Agent model.
    pub model: String,
    /// Enabled tools.
    pub tools: Vec<String>,
    /// Enabled skills.
    pub skills: Vec<String>,
    /// Explicitly bound MCP server display names.
    pub mcp_servers: Vec<String>,
    /// Conversation starters.
    pub conversation_starters: Vec<String>,
    /// Public Action names.
    pub actions: Vec<String>,
    /// Source Agent revision.
    pub version: i32,
    /// Number of installations.
    pub install_count: i64,
    /// Number of runs executed through installed copies.
    pub run_count: i64,
    /// Whether the listing is visible in the catalog.
    pub published: bool,
    /// Whether the caller's current space has installed the listing.
    pub installed: bool,
    /// Source version currently installed in this space.
    pub installed_version: Option<i32>,
    /// Whether the internal market has a newer source version.
    pub update_available: bool,
    /// Whether the caller favorited the listing.
    pub favorited: bool,
    /// First publication timestamp.
    pub published_at: DateTime<Utc>,
    /// Last listing update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// One day of Agent Store creator analytics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStoreAnalyticsDayView {
    /// UTC day.
    pub day: NaiveDate,
    /// Installations that day.
    pub installs: i64,
    /// Runs of installed copies that day.
    pub runs: i64,
}

/// Creator analytics for one Agent Store listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStoreAnalyticsView {
    /// Listing identifier.
    pub listing_id: AgentListingId,
    /// Lifetime installation count.
    pub installs_total: i64,
    /// Lifetime run count.
    pub runs_total: i64,
    /// Requested lookback window in days.
    pub days: i64,
    /// Daily series, oldest first, including zero-value days.
    pub daily: Vec<AgentStoreAnalyticsDayView>,
}

/// Sort order for Agent Store queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStoreSort {
    /// Most installed listings first.
    Popular,
    /// Recently published listings first.
    Newest,
}

/// Filters for a public Agent Store query.
#[derive(Clone, Debug)]
pub struct AgentStoreFilter {
    /// Search text.
    pub query: String,
    /// Optional category.
    pub category: Option<String>,
    /// Sort order.
    pub sort: AgentStoreSort,
    /// Maximum rows.
    pub limit: i64,
    /// Rows to skip.
    pub offset: i64,
    /// Restrict results to the caller's favorites.
    pub favorites_only: bool,
}

/// Metadata of a revocable Agent share link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Shared Agent.
    pub agent_id: AgentId,
    /// Optional expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// A share plus its one-time plaintext token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedAgentShareView {
    /// Share metadata.
    pub share: AgentShareView,
    /// Plaintext bearer token; returned only once.
    pub token: String,
    /// Relative public path.
    pub path: String,
}

/// Public, non-secret profile of a shared Agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PublicAgentShareView {
    /// Share identifier.
    pub id: Uuid,
    /// Agent display name.
    pub name: String,
    /// Public description.
    pub description: String,
    /// Suggested opening prompts.
    pub conversation_starters: Vec<String>,
    /// Model identifier used by the Agent.
    pub model: String,
    /// Capability/tool names.
    pub tools: Vec<String>,
    /// Skill names.
    pub skills: Vec<String>,
    /// Action names exposed as capabilities, without URLs or credentials.
    pub actions: Vec<String>,
    /// Published Agent revision.
    pub version: i32,
    /// Optional link expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Publication timestamp.
    pub created_at: DateTime<Utc>,
}

/// A registered MCP server as the client sees it. Bearer tokens are never
/// returned; only `has_bearer` reports whether one is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpServerView {
    pub id: McpServerId,
    pub name: String,
    pub transport: String,
    pub endpoint: Option<String>,
    pub command: Option<String>,
    pub args: serde_json::Value,
    pub has_bearer: bool,
    pub oauth_enabled: bool,
    pub oauth_connected: bool,
    pub oauth_connections: Vec<McpOAuthConnectionView>,
    pub oauth_default_connection_id: Option<Uuid>,
    pub oauth_expires_at: Option<DateTime<Utc>>,
    pub oauth_scope: Option<String>,
    pub allowed_tools: Vec<String>,
    pub approval_policy: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One OAuth account connected to an MCP server by the current user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthConnectionView {
    /// Connection identifier.
    pub id: Uuid,
    /// User-visible label.
    pub label: String,
    /// Optional non-secret account hint.
    pub account_hint: String,
    /// Whether this connection is used when a run does not override it.
    pub is_default: bool,
    /// Access-token expiry.
    pub expires_at: Option<DateTime<Utc>>,
    /// Granted OAuth scope.
    pub scope: Option<String>,
    /// When the account was connected.
    pub connected_at: Option<DateTime<Utc>>,
}

/// One managed lifecycle hook configured for a space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentHookView {
    /// Hook identifier.
    pub id: Uuid,
    /// Stable display name.
    pub name: String,
    /// Lifecycle event name.
    pub event: String,
    /// Optional regex matcher.
    pub matcher: String,
    /// `mcp_tool` or `command`.
    pub handler_type: String,
    /// Connected MCP server name.
    pub server_name: Option<String>,
    /// MCP tool invoked by the hook.
    pub tool_name: Option<String>,
    /// Shell command for command handlers.
    pub command: Option<String>,
    /// JSON object template for tool arguments.
    pub input_template: serde_json::Value,
    /// Per-hook execution timeout.
    pub timeout_secs: i32,
    /// Whether the hook is enabled.
    pub enabled: bool,
    /// Administrator who created the hook.
    pub created_by_user_id: UserId,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Fields required to create or replace one managed hook.
#[derive(Clone, Debug)]
pub struct AgentHookInput {
    /// Stable display name.
    pub name: String,
    /// Lifecycle event name.
    pub event: String,
    /// Optional regex matcher.
    pub matcher: String,
    /// `mcp_tool` or `command`.
    pub handler_type: String,
    /// Connected MCP server name.
    pub server_name: Option<String>,
    /// MCP tool invoked by the hook.
    pub tool_name: Option<String>,
    /// Shell command for command handlers.
    pub command: Option<String>,
    /// JSON object template for tool arguments.
    pub input_template: serde_json::Value,
    /// Per-hook execution timeout.
    pub timeout_secs: i32,
    /// Whether the hook is enabled.
    pub enabled: bool,
}

/// Fields required to register an MCP server.
#[derive(Clone, Debug)]
pub struct NewMcpServerInput {
    pub name: String,
    pub transport: String,
    pub endpoint: Option<String>,
    pub command: Option<String>,
    pub args: serde_json::Value,
    pub bearer: Option<String>,
    pub oauth_enabled: bool,
    pub oauth_client_id: Option<String>,
    pub allowed_tools: Vec<String>,
    pub approval_policy: String,
    pub enabled: bool,
}

/// Partial update of an MCP registration.
#[derive(Clone, Debug, Default)]
pub struct McpServerPatchInput {
    pub endpoint: Option<String>,
    pub command: Option<String>,
    pub args: Option<serde_json::Value>,
    pub allowed_tools: Option<Vec<String>>,
    pub approval_policy: Option<String>,
    pub enabled: Option<bool>,
    pub oauth_enabled: Option<bool>,
}

/// An imported skill as the client sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkillView {
    pub id: SkillId,
    pub name: String,
    pub description: String,
    pub version: String,
    pub body: String,
    pub scripts: Vec<String>,
    pub assets: Vec<String>,
    pub source_url: Option<String>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Fields required to import one skill.
#[derive(Clone, Debug)]
pub struct NewSkillInput {
    pub name: String,
    pub description: String,
    pub version: String,
    pub body: String,
    pub scripts: Vec<String>,
    pub assets: Vec<String>,
    pub source_url: Option<String>,
}

/// Partial update of an imported skill.
#[derive(Clone, Debug, Default)]
pub struct SkillPatchInput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    pub body: Option<String>,
    pub enabled: Option<bool>,
}

/// One server-delivered workspace plugin descriptor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePluginView {
    pub id: Uuid,
    pub plugin_id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub manifest_url: Option<String>,
    pub manifest: serde_json::Value,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Effective team configuration delivered to clients for one space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamConfigView {
    pub space: SpaceView,
    pub parent_space_id: Option<SpaceId>,
    pub inherit_from_parent: bool,
    pub ancestors: Vec<SpaceView>,
    pub default_model: Option<String>,
    pub allowed_models: Vec<String>,
    pub workspace_instructions: String,
    pub models: Vec<ModelView>,
    pub mcp_servers: Vec<McpServerView>,
    pub skills: Vec<SkillView>,
    pub plugins: Vec<WorkspacePluginView>,
}

/// Space-level policy visible to every member.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpaceSettingsView {
    pub allowed_models: Vec<String>,
    pub allowed_ip_cidrs: Vec<String>,
    pub agent_store_browsing_enabled: bool,
    pub agent_store_publishing_enabled: bool,
    pub default_model: Option<String>,
    pub embedding_model: Option<String>,
    pub speech_model: Option<String>,
    pub transcription_model: Option<String>,
    pub workspace_instructions: String,
    pub retention_days: Option<i32>,
    pub run_quota_per_day: Option<i32>,
    pub member_run_quota_per_day: Option<i32>,
    pub legal_hold: bool,
    pub legal_hold_reason: String,
    pub legal_hold_updated_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

/// A workspace email domain and its DNS verification state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDomainView {
    /// Domain configuration identifier.
    pub id: Uuid,
    /// Normalized lowercase domain.
    pub domain: String,
    /// Role granted to matching verified emails.
    pub auto_join_role: lanting_authz::Role,
    /// Whether the DNS TXT record has been verified.
    pub verified: bool,
    /// Pending DNS TXT token, omitted after verification.
    pub verification_token: Option<String>,
    /// DNS TXT record name while verification is pending.
    pub verification_record: Option<String>,
    /// Exact DNS TXT value while verification is pending.
    pub verification_value: Option<String>,
    /// Verification timestamp.
    pub verified_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Workspace audit webhook configuration and delivery health.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditWebhookView {
    /// Whether an endpoint and signing secret have been configured.
    pub configured: bool,
    /// Whether new audit events are currently queued.
    pub enabled: bool,
    /// Destination URL, when configured.
    pub endpoint: Option<String>,
    /// Whether an encrypted signing secret exists.
    pub secret_configured: bool,
    /// Plaintext secret returned once after creation or rotation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Last configuration update.
    pub updated_at: Option<DateTime<Utc>>,
    /// Most recent successful delivery.
    pub last_delivery_at: Option<DateTime<Utc>>,
    /// Most recent delivery error.
    pub last_error: Option<String>,
    /// Consecutive failed delivery attempts.
    pub consecutive_failures: i32,
}

/// A personal access token view; plaintext is returned only on creation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatView {
    pub id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// One service account; plaintext tokens are never included here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceAccountView {
    pub id: Uuid,
    pub name: String,
    pub role: lanting_authz::Role,
    pub enabled: bool,
    pub created_by_user_id: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One service-account token; plaintext is returned only when created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceAccountTokenView {
    pub id: Uuid,
    pub service_account_id: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub created_by_user_id: Option<UserId>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// One message inside an imported chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMessageRole {
    User,
    Assistant,
}

/// Imported user custom instructions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportProject {
    pub name: String,
    pub instructions: String,
    pub default_model: Option<String>,
}

/// One imported chat message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportMessage {
    pub role: ImportMessageRole,
    pub content: String,
}

/// One imported conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportChat {
    pub title: String,
    pub project: Option<String>,
    pub messages: Vec<ImportMessage>,
}

/// One imported long-term memory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportMemory {
    pub content: String,
    pub pinned: bool,
}

/// One imported saved prompt or slash command.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportPrompt {
    pub title: String,
    pub body: String,
}

/// One imported skill.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportSkill {
    pub name: String,
    pub description: String,
    #[serde(default = "default_import_skill_version")]
    pub version: String,
    pub body: String,
}

/// One imported MCP server registration without credentials.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportMcpServer {
    pub name: String,
    pub transport: String,
    pub endpoint: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub allowed_tools: Vec<String>,
    #[serde(default = "default_import_mcp_approval")]
    pub approval_policy: String,
}

/// One imported lifecycle hook.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportHook {
    pub name: String,
    pub event: String,
    pub matcher: String,
    pub handler_type: String,
    pub server_name: Option<String>,
    pub tool_name: Option<String>,
    pub command: Option<String>,
    #[serde(default = "default_import_input_template")]
    pub input_template: serde_json::Value,
    #[serde(default = "default_import_hook_timeout")]
    pub timeout_secs: i32,
    #[serde(default = "default_import_enabled")]
    pub enabled: bool,
}

/// One imported reusable Agent/subagent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportAgent {
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    #[serde(default = "default_import_agent_model")]
    pub model: String,
    pub tools: Vec<String>,
    pub skills: Vec<String>,
    pub budget: Option<serde_json::Value>,
    pub conversation_starters: Vec<String>,
}

fn default_import_skill_version() -> String {
    "1.0.0".to_owned()
}

fn default_import_mcp_approval() -> String {
    "ask".to_owned()
}

fn default_import_input_template() -> serde_json::Value {
    serde_json::json!({})
}

fn default_import_hook_timeout() -> i32 {
    600
}

fn default_import_enabled() -> bool {
    true
}

fn default_import_agent_model() -> String {
    "mock-model".to_owned()
}

/// Normalized setup bundle accepted by the import preview and import routes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceImportBundle {
    pub custom_instructions: String,
    pub projects: Vec<ImportProject>,
    pub chats: Vec<ImportChat>,
    pub memories: Vec<ImportMemory>,
    #[serde(alias = "slash_commands")]
    pub prompts: Vec<ImportPrompt>,
    pub skills: Vec<ImportSkill>,
    pub mcp_servers: Vec<ImportMcpServer>,
    pub hooks: Vec<ImportHook>,
    #[serde(alias = "subagents")]
    pub agents: Vec<ImportAgent>,
}

/// Import request including the source agent label.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceImportInput {
    pub source: String,
    #[serde(default)]
    pub payload: WorkspaceImportBundle,
}

/// Item counts returned by import preview and execution.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportCounts {
    pub custom_instructions: usize,
    pub projects: usize,
    pub chats: usize,
    pub messages: usize,
    pub memories: usize,
    pub prompts: usize,
    pub skills: usize,
    pub mcp_servers: usize,
    pub hooks: usize,
    pub agents: usize,
}

/// Non-mutating preview of one import bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceImportPreview {
    pub source: String,
    pub counts: ImportCounts,
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    pub needs_setup: Vec<String>,
}

/// Result of one completed import.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceImportResult {
    pub source: String,
    pub imported: ImportCounts,
    pub skipped: ImportCounts,
    pub warnings: Vec<String>,
    pub needs_setup: Vec<String>,
    pub project_ids: Vec<ProjectId>,
    pub session_ids: Vec<SessionId>,
    pub agent_ids: Vec<AgentId>,
}

/// One session discovered by the local import scanner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportScanSessionView {
    /// Opaque key passed back to the import endpoint.
    pub key: String,
    /// Human readable session title.
    pub title: String,
    /// Source agent label.
    pub source: String,
    /// Workspace-relative file path.
    pub path: String,
    /// Number of user/assistant messages found.
    pub message_count: usize,
    /// Short preview of the first user message.
    pub preview: String,
}

/// Result of authenticating a bearer token against the SCIM directory scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScimTokenAuth {
    /// The PAT has the `scim` scope and an administrator role.
    Authorized(Principal),
    /// The PAT is valid but does not carry the required scope.
    InsufficientScope,
    /// The PAT belongs to a member or viewer and cannot manage the directory.
    Forbidden,
}

/// One SCIM 2.0 user resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScimUserView {
    /// Local user identifier exposed as the SCIM resource id.
    pub user_id: UserId,
    /// Stable external identifier supplied by the identity provider.
    pub external_id: Option<String>,
    /// Normalized userName.
    pub user_name: String,
    /// Human-readable display name.
    pub display_name: String,
    /// Effective workspace role.
    pub role: lanting_authz::Role,
    /// Whether the identity can currently access the space.
    pub active: bool,
    /// Provisioning timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Partial SCIM user update; nested `Some(None)` clears `external_id`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScimUserUpdate {
    /// Replacement external identifier.
    pub external_id: Option<Option<String>>,
    /// Replacement normalized email.
    pub user_name: Option<String>,
    /// Replacement display name.
    pub display_name: Option<String>,
    /// Replacement activation state.
    pub active: Option<bool>,
}

/// Fields required to create an agent.
#[derive(Clone, Debug)]
pub struct NewAgentInput {
    /// Short role label.
    pub role: String,
    /// Name.
    pub name: String,
    /// Public description.
    pub description: String,
    /// System prompt.
    pub system_prompt: String,
    /// Model.
    pub model: String,
    /// Tool allowlist.
    pub tools: Vec<String>,
    /// Skill allowlist.
    pub skills: Vec<String>,
    /// Explicit MCP server bindings.
    pub mcp_server_ids: Vec<McpServerId>,
    /// Budget JSON.
    pub budget: Option<serde_json::Value>,
    /// Suggested prompts.
    pub conversation_starters: Vec<String>,
    /// Attached knowledge collections.
    pub knowledge_collection_ids: Vec<CollectionId>,
    /// Custom HTTP Actions.
    pub actions: Vec<AgentActionInput>,
    /// `private` or `team`.
    pub visibility: String,
}

/// Partial update of an agent definition.
#[derive(Clone, Debug, Default)]
pub struct AgentPatch {
    /// New role label.
    pub role: Option<String>,
    /// New name.
    pub name: Option<String>,
    /// New public description.
    pub description: Option<String>,
    /// New system prompt.
    pub system_prompt: Option<String>,
    /// New model.
    pub model: Option<String>,
    /// New tool allowlist.
    pub tools: Option<Vec<String>>,
    /// New skill allowlist.
    pub skills: Option<Vec<String>>,
    /// New MCP server bindings.
    pub mcp_server_ids: Option<Vec<McpServerId>>,
    /// New budget JSON.
    pub budget: Option<serde_json::Value>,
    /// New conversation starters.
    pub conversation_starters: Option<Vec<String>>,
    /// New attached knowledge collections.
    pub knowledge_collection_ids: Option<Vec<CollectionId>>,
    /// New custom HTTP Actions.
    pub actions: Option<Vec<AgentActionInput>>,
    /// New enabled flag.
    pub enabled: Option<bool>,
    /// New visibility.
    pub visibility: Option<String>,
}

/// A remote computer as the client sees it (`GET /computers`).
///
/// The field names and types are the M3 contract:
/// `{id,name,state,image,cpu_limit,memory_mb,expires_at,created_at}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComputerView {
    /// Computer identifier.
    pub id: ComputerId,
    /// Human readable name.
    pub name: String,
    /// Lifecycle state (`provisioning` / `ready` / `idle` / `suspended` /
    /// `destroyed`).
    pub state: ComputerState,
    /// Container image.
    pub image: String,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Lease deadline, when the computer expires on its own.
    pub expires_at: Option<DateTime<Utc>>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// One reusable cloud-computer environment profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentProfileView {
    pub id: Uuid,
    pub space_id: SpaceId,
    pub name: String,
    pub description: String,
    pub image: String,
    pub cpu_limit: i32,
    pub memory_mb: i32,
    pub install_script: String,
    pub start_script: String,
    pub env_vars: BTreeMap<String, String>,
    pub required_secrets: Vec<String>,
    pub network_secrets: Vec<String>,
    pub vpn_secret: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub published: bool,
    pub visibility: String,
    pub created_by_user_id: Option<UserId>,
    pub can_edit: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Fields required to create or replace an environment profile.
#[derive(Clone, Debug)]
pub struct EnvironmentProfileInput {
    pub name: String,
    pub description: String,
    pub image: String,
    pub cpu_limit: i32,
    pub memory_mb: i32,
    pub install_script: String,
    pub start_script: String,
    pub env_vars: BTreeMap<String, String>,
    pub required_secrets: Vec<String>,
    pub network_secrets: Vec<String>,
    pub vpn_secret: Option<String>,
    pub allowed_hosts: Vec<String>,
    pub published: bool,
    pub visibility: String,
}

/// Redacted metadata of one personal environment secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentSecretView {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Filters of `GET /sessions`.
#[derive(Clone, Copy, Debug)]
pub struct SessionFilter {
    /// Narrows the list to the sessions of one project.
    pub project_id: Option<ProjectId>,
    /// `None` hides archived sessions (the M0 behaviour); `Some(false)` hides
    /// them explicitly; `Some(true)` returns only the archived ones.
    pub archived: Option<bool>,
    /// Maximum number of sessions to return.
    pub limit: i64,
    /// Number of sessions to skip.
    pub offset: i64,
}

impl Default for SessionFilter {
    fn default() -> Self {
        Self {
            project_id: None,
            archived: None,
            limit: 50,
            offset: 0,
        }
    }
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

/// Bulk action over visible sessions or caller-owned root chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionBulkAction {
    /// Move sessions into the archive.
    Archive,
    /// Restore sessions from the archive.
    Unarchive,
    /// Pin selected sessions.
    Pin,
    /// Unpin selected sessions.
    Unpin,
    /// Permanently delete matching sessions.
    Delete,
    /// Move selected sessions into a project or detach them.
    Move,
}

impl SessionBulkAction {
    /// Stable audit action suffix.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
            Self::Delete => "delete",
            Self::Move => "move",
        }
    }
}

/// Validated bulk session operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionBulkInput {
    /// Operation to apply.
    pub action: SessionBulkAction,
    /// Explicit session ids, or `None` for caller-owned root chats.
    pub session_ids: Option<Vec<SessionId>>,
    /// Optional project filter for an all-sessions operation.
    pub project_id: Option<ProjectId>,
    /// Destination project for `move`; `Some(None)` detaches sessions.
    pub target_project_id: Option<Option<ProjectId>>,
}

/// Result of a bulk session operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionBulkResultView {
    /// Operation that ran.
    pub action: SessionBulkAction,
    /// Number of affected sessions.
    pub affected: u64,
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
    /// Optional shared repository URL.
    pub repository_url: Option<String>,
    /// `space` or `private`.
    pub visibility: String,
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
    /// New repository URL.
    pub repository_url: Option<Option<String>>,
    /// New visibility.
    pub visibility: Option<String>,
}

/// A knowledge collection as the client sees it (`GET /collections`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CollectionView {
    /// Collection identifier.
    pub id: CollectionId,
    /// Project the collection belongs to, when it holds project files.
    pub project_id: Option<ProjectId>,
    /// Human readable name, unique inside the space.
    pub name: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// A document as the client sees it (`GET /documents`).
///
/// The extracted text is never part of this view: it can be large and the
/// client only needs the ingestion state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocumentView {
    /// Document identifier.
    pub id: DocumentId,
    /// Collection the document is filed into, when it is filed.
    pub collection_id: Option<CollectionId>,
    /// Human readable name.
    pub name: String,
    /// MIME type of the uploaded content.
    pub mime: String,
    /// Size of the content in bytes.
    pub byte_size: i64,
    /// Object-storage key for direct uploads.
    pub object_key: Option<String>,
    /// Ingestion state (`pending`, `indexing`, `ready` or `failed`).
    pub status: DocumentStatus,
    /// Why ingestion failed, when it did.
    pub error: Option<String>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// One hit of `GET /knowledge/search`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchHitView {
    /// Identifier of the matching chunk.
    pub chunk_id: ChunkId,
    /// Document the chunk belongs to.
    pub document_id: DocumentId,
    /// Name of that document.
    pub document_name: String,
    /// Chunk text.
    pub content: String,
    /// Page number, when the extractor reported one.
    pub page: Option<i32>,
    /// Offset of the chunk in the source text, in characters.
    pub char_offset: i32,
    /// Fused RRF score; higher is better.
    pub score: f64,
}

/// Grouped workspace search results shown in the global search dialog.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSearchView {
    /// Original query after trimming.
    pub query: String,
    /// Matching non-temporary sessions, active and archived.
    pub sessions: Vec<SessionView>,
    /// Matching projects visible to the caller.
    pub projects: Vec<ProjectView>,
    /// Matching Canvas pages/artifacts.
    pub artifacts: Vec<ArtifactView>,
    /// Matching personal file library entries.
    pub files: Vec<UserFileView>,
    /// Matching knowledge documents.
    pub documents: Vec<DocumentView>,
    /// Matching knowledge chunks.
    pub knowledge: Vec<SearchHitView>,
}

/// A source citation returned when opening a knowledge hit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CitationView {
    /// Chunk identifier.
    pub chunk_id: ChunkId,
    /// Document identifier.
    pub document_id: DocumentId,
    /// Document name.
    pub document_name: String,
    /// Chunk text.
    pub content: String,
    /// Page number, when known.
    pub page: Option<i32>,
    /// Character offset in the source.
    pub char_offset: i32,
}

/// Fields of `POST /documents`.
#[derive(Clone, Debug)]
pub struct NewDocumentInput {
    /// Collection the document is filed into, when it is filed.
    pub collection_id: Option<CollectionId>,
    /// Human readable name.
    pub name: String,
    /// MIME type of the content (`text/plain`, `text/markdown` or `text/html`).
    pub mime: String,
    /// Extracted plain text; the worker chunks and embeds it.
    pub content: String,
    /// Direct-upload object key.
    pub object_key: Option<String>,
    /// Declared object size for direct uploads.
    pub byte_size: Option<i64>,
}

/// One personal file library item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserFileView {
    /// File identifier.
    pub id: UserFileId,
    /// Original file name.
    pub name: String,
    /// MIME type.
    pub mime: String,
    /// `text`, `image`, `document` or `audio`.
    pub kind: String,
    /// File size in bytes.
    pub byte_size: i64,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Object-storage key, kept internal.
    #[serde(skip_serializing)]
    pub object_key: String,
}

/// Metadata used to register one uploaded library file.
#[derive(Clone, Debug)]
pub struct NewUserFileInput {
    /// Original file name.
    pub name: String,
    /// MIME type.
    pub mime: String,
    /// `text`, `image`, `document` or `audio`.
    pub kind: String,
    /// File size in bytes.
    pub byte_size: i64,
    /// Object-storage key.
    pub object_key: String,
}

/// A knowledge search request (`GET /knowledge/search`).
#[derive(Clone, Debug)]
pub struct KnowledgeSearchRequest {
    /// The user's query.
    pub query: String,
    /// Narrows the search to one collection.
    pub collection_id: Option<CollectionId>,
    /// Narrows the search to one project's files.
    pub project_id: Option<ProjectId>,
    /// How many hits to return.
    pub top_k: i64,
}

/// One space the authenticated user belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipView {
    /// Space identifier.
    pub space_id: SpaceId,
    /// Space display name.
    pub space_name: String,
    /// Space description.
    pub space_description: String,
    /// Parent space for inherited team configuration.
    pub parent_space_id: Option<SpaceId>,
    /// Whether the space inherits its parent's configuration.
    pub inherit_from_parent: bool,
    /// Role inside the space.
    pub role: lanting_authz::Role,
    /// Membership creation time.
    pub created_at: DateTime<Utc>,
}

/// One space in the current tenant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceView {
    /// Space identifier.
    pub id: SpaceId,
    /// Space display name.
    pub name: String,
    /// Space description.
    pub description: String,
    /// Parent space for inherited team configuration.
    pub parent_space_id: Option<SpaceId>,
    /// Whether the space inherits its parent's configuration.
    pub inherit_from_parent: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Fields used when creating a space and initializing its team configuration.
#[derive(Clone, Debug, Default)]
pub struct CreateSpaceInput {
    pub name: String,
    pub description: String,
    pub parent_space_id: Option<SpaceId>,
    pub inherit_from_parent: bool,
    pub default_model: Option<String>,
    pub allowed_models: Option<Vec<String>>,
    pub workspace_instructions: Option<String>,
}

/// Fields used when updating a space and its team configuration.
#[derive(Clone, Debug, Default)]
pub struct UpdateSpaceInput {
    pub name: String,
    pub description: Option<String>,
    pub parent_space_id: Option<Option<SpaceId>>,
    pub inherit_from_parent: Option<bool>,
    pub default_model: Option<Option<String>>,
    pub allowed_models: Option<Vec<String>>,
    pub workspace_instructions: Option<String>,
}

/// Current authenticated user and their workspace memberships.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeView {
    /// Local user identifier.
    pub user_id: UserId,
    /// Email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Tenant of the current authentication context.
    pub tenant_id: TenantId,
    /// Spaces available to this user.
    pub memberships: Vec<MembershipView>,
    /// Client preferences stored with the account.
    pub preferences: serde_json::Value,
    /// Whether the user must change the initial local password.
    #[serde(default)]
    pub must_change_password: bool,
    /// Whether the first-login workspace setup wizard has been completed.
    #[serde(default = "default_true")]
    pub setup_completed: bool,
}

fn default_true() -> bool {
    true
}

/// Public builder profile and domain verification state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuilderProfileView {
    /// Public builder display name.
    pub display_name: String,
    /// Public website URL.
    pub website_url: Option<String>,
    /// Domain requiring DNS verification.
    pub domain: Option<String>,
    /// Whether the domain is verified.
    pub domain_verified: bool,
    /// Current verification token, when unverified.
    pub verification_token: Option<String>,
    /// DNS TXT record name, when a domain is configured.
    pub verification_record: Option<String>,
    /// Exact DNS TXT value, when unverified.
    pub verification_value: Option<String>,
    /// Verification timestamp.
    pub verified_at: Option<DateTime<Utc>>,
    /// Last profile update timestamp.
    pub updated_at: Option<DateTime<Utc>>,
}

/// One published Site shown in a public profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicProfileSiteView {
    /// Published Site identifier.
    pub id: Uuid,
    /// Public Site slug.
    pub slug: String,
    /// Published Site title.
    pub title: String,
    /// Published Site description.
    pub description: String,
    /// Source Canvas artifact kind.
    pub kind: String,
    /// Source Canvas artifact language.
    pub language: String,
    /// Relative public Site path.
    pub path: String,
    /// Last Site update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Public account profile resolved by its shareable slug.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicProfileView {
    /// Public account display name.
    pub display_name: String,
    /// Public profile slug.
    pub slug: String,
    /// Short public biography.
    pub bio: String,
    /// Selected published Sites.
    pub sites: Vec<PublicProfileSiteView>,
    /// Last profile update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Caller-owned public profile configuration and selectable Sites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyPublicProfileView {
    /// Account display name.
    pub display_name: String,
    /// Configured slug, when one has been saved.
    pub slug: Option<String>,
    /// Short public biography.
    pub bio: String,
    /// Whether the profile is publicly visible.
    pub is_public: bool,
    /// Relative public profile path when configured.
    pub path: Option<String>,
    /// Selected published Sites.
    pub sites: Vec<PublicProfileSiteView>,
    /// Every currently published Site owned by the caller.
    pub available_sites: Vec<PublicProfileSiteView>,
    /// Last configuration update timestamp.
    pub updated_at: Option<DateTime<Utc>>,
}

/// One member of the active space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberView {
    /// User identifier.
    pub user_id: UserId,
    /// Email address.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Role inside the active space.
    pub role: lanting_authz::Role,
    /// Membership creation time.
    pub created_at: DateTime<Utc>,
}

/// A space invitation safe to return to administrators.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationView {
    /// Invitation identifier.
    pub id: Uuid,
    /// Target space.
    pub space_id: SpaceId,
    /// Invited email.
    pub email: String,
    /// Role granted on acceptance.
    pub role: lanting_authz::Role,
    /// Expiry timestamp.
    pub expires_at: DateTime<Utc>,
    /// Acceptance timestamp.
    pub accepted_at: Option<DateTime<Utc>>,
    /// Revocation timestamp.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
}

/// Invitation plus its one-time plaintext token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedInvitationView {
    /// Redacted invitation metadata.
    pub invitation: InvitationView,
    /// One-time token; returned only on creation.
    pub token: String,
}

/// One audit event returned to space administrators.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEventView {
    /// Monotonic event identifier.
    pub id: i64,
    /// Acting user, when known.
    pub user_id: Option<UserId>,
    /// Stable action name.
    pub action: String,
    /// Resource identifier or type.
    pub resource: String,
    /// Non-secret metadata.
    pub metadata: serde_json::Value,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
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
        input: CreateSessionInput<'_>,
    ) -> Result<SessionView, StoreError>;

    /// Applies a partial update to a session.
    async fn update_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        patch: SessionPatch,
    ) -> Result<SessionView, StoreError>;

    /// Loads the caller's private composer draft for a session.
    async fn get_session_draft(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<SessionDraftView, StoreError>;

    /// Saves or clears the caller's private composer draft for a session.
    async fn save_session_draft(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        text: &str,
    ) -> Result<SessionDraftView, StoreError>;

    /// Deletes a session and everything that hangs off it.
    async fn delete_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<(), StoreError>;

    /// Applies an atomic bulk session operation.
    async fn bulk_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: SessionBulkInput,
    ) -> Result<SessionBulkResultView, StoreError>;

    /// Loads the caller's locked-chat PIN status.
    async fn get_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<LockedChatPinView, LockedChatError>;

    /// Creates or rotates the caller's locked-chat PIN.
    async fn set_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        current_pin: Option<&str>,
        new_pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError>;

    /// Removes the caller's PIN after verifying it and unlocks their chats.
    async fn remove_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError>;

    /// Verifies the PIN and issues a short-lived unlock grant.
    async fn unlock_locked_chat(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatUnlockView, LockedChatError>;

    /// Lists locked conversations when the presented unlock hash is valid.
    async fn list_locked_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SessionView>, StoreError>;

    /// Locks one caller-owned conversation family.
    async fn lock_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError>;

    /// Unlocks one conversation family with a valid unlock grant.
    async fn unlock_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError>;

    /// Lists participants of a group conversation.
    async fn list_session_participants(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionParticipantView>, StoreError>;

    /// Adds space members to a group conversation.
    async fn add_session_participants(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_ids: &[UserId],
    ) -> Result<Vec<SessionParticipantView>, StoreError>;

    /// Removes one non-owner participant from a group conversation.
    async fn remove_session_participant(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, StoreError>;

    /// Lists message author attribution for one session.
    async fn list_message_authors(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<MessageAuthorView>, StoreError>;

    /// Appends a human-authored group message without starting a run.
    async fn append_group_message(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        actor_user_id: UserId,
    ) -> Result<Message, StoreError>;

    /// Lists the latest read position for every group participant that read.
    async fn list_session_read_cursors(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionReadCursorView>, StoreError>;

    /// Advances one participant's read position in a group conversation.
    async fn mark_session_read(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
        message_id: MessageId,
    ) -> Result<SessionReadCursorView, StoreError>;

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

    /// Searches sessions, projects, pages, files, and knowledge in one space.
    async fn search_workspace(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        query: &str,
        limit: i64,
    ) -> Result<WorkspaceSearchView, StoreError>;

    /// Lists the newest messages of a session in chronological order.
    async fn list_messages(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError>;

    /// Lists messages immediately before `before_message_id` in chronological order.
    async fn list_messages_before(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: MessageId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError>;

    /// Lists a page of user-authored turns and the session's total turn count.
    async fn list_session_turns(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        limit: i64,
    ) -> Result<SessionTurnPageView, StoreError>;

    /// Predicts one natural next user message for the latest assistant turn.
    async fn predict_session_message(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        model: Option<&str>,
    ) -> Result<PredictionView, PredictionError>;

    /// Loads one session and its complete transcript for export.
    async fn export_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<SessionExportData, StoreError>;

    /// Searches workspace conversations for compliance and eDiscovery.
    async fn search_compliance(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: ComplianceSearchFilter,
    ) -> Result<ComplianceExportView, StoreError>;

    /// Creates a queued run and stores its user message.
    ///
    /// The model the run executes against is chosen by the backend (see
    /// [`PgBackend::with_model`]).
    async fn create_run(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<RunView, StoreError>;

    /// Lists plans belonging to one conversation.
    async fn list_plans(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _session_id: SessionId,
    ) -> Result<Vec<PlanView>, StoreError> {
        Ok(Vec::new())
    }

    /// Replaces an editable plan draft.
    async fn update_plan(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _plan_id: Uuid,
        _input: PlanInputView,
    ) -> Result<PlanView, StoreError> {
        Err(StoreError::Conflict(
            "plans are unavailable in this backend".to_owned(),
        ))
    }

    /// Confirms a plan snapshot, creates a goal, and queues its first run.
    async fn confirm_plan(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _plan_id: Uuid,
        _options: RunOptions,
    ) -> Result<PlanGoalView, StoreError> {
        Err(StoreError::Conflict(
            "plans are unavailable in this backend".to_owned(),
        ))
    }

    /// Lists goals belonging to one conversation.
    async fn list_goals(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _session_id: SessionId,
    ) -> Result<Vec<GoalView>, StoreError> {
        Ok(Vec::new())
    }

    /// Updates editable goal content before start or while paused/waiting.
    async fn update_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _input: GoalInputView,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Confirms a proposed goal and queues its first run.
    async fn start_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _options: RunOptions,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Resumes a paused or waiting goal.
    async fn resume_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _options: RunOptions,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Pauses a goal.
    async fn pause_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Cancels a goal.
    async fn cancel_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Marks a goal complete.
    async fn complete_goal(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _goal_id: Uuid,
        _actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        Err(StoreError::Conflict(
            "goals are unavailable in this backend".to_owned(),
        ))
    }

    /// Forks a session before `before_message_id` and starts a new run with
    /// `parts` as the user's replacement message.
    async fn create_branch(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<SessionBranchView, StoreError>;

    /// Returns the root conversation and every branch of a session, root first.
    async fn session_family(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionFamilyView>, StoreError>;

    /// Lists the caller's message feedback for one session.
    async fn list_message_feedback(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<Vec<MessageFeedbackView>, StoreError>;

    /// Creates, updates, or clears one user's feedback for a message.
    async fn set_message_feedback(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        message_id: MessageId,
        user_id: UserId,
        rating: Option<i16>,
        reason: &str,
    ) -> Result<Option<MessageFeedbackView>, StoreError>;

    /// Creates a read-only public share link for a session.
    async fn create_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<SessionShareView, StoreError>;

    /// Lists share metadata for a session.
    async fn list_session_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionShareView>, StoreError>;

    /// Revokes one share link.
    async fn revoke_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<SessionShareView, StoreError>;

    /// Resolves a public share by its token hash.
    async fn public_session_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicSessionShareView>, StoreError>;

    /// Copies a public transcript into the caller's space as a new session.
    async fn fork_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<Option<SessionView>, StoreError>;

    /// Resolves a generated media blob by its token hash.
    async fn generated_media(
        &self,
        token_hash: &str,
    ) -> Result<Option<media::GeneratedMediaContent>, StoreError>;

    /// Lists scheduled tasks in one space.
    async fn list_tasks(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ScheduledTaskView>, StoreError>;

    /// Creates a scheduled task owned by the caller.
    async fn create_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewTaskInput,
    ) -> Result<ScheduledTaskView, StoreError>;

    /// Applies a partial update to a scheduled task.
    async fn update_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        patch: TaskPatch,
    ) -> Result<ScheduledTaskView, StoreError>;

    /// Deletes a scheduled task.
    async fn delete_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Lists Pulse digests for one user, newest first.
    async fn list_pulse_digests(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<Vec<PulseDigestView>, StoreError>;

    /// Generates and stores a new Pulse digest from workspace signals.
    async fn generate_pulse_digest(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<PulseDigestView, StoreError>;

    /// Marks one Pulse digest read.
    async fn mark_pulse_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: Uuid,
    ) -> Result<PulseDigestView, StoreError>;

    /// Lists in-app notifications for one user.
    async fn list_notifications(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<Vec<NotificationView>, StoreError>;

    /// Aggregates active runs, recent runs, watched tasks and notifications.
    async fn get_activity(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<ActivityView, StoreError>;

    /// Marks one notification read.
    async fn mark_notification_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: Uuid,
    ) -> Result<NotificationView, StoreError>;

    /// Marks every unread notification read.
    async fn mark_all_notifications_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<u64, StoreError>;

    /// Makes a task due on the next worker scan.
    async fn trigger_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<ScheduledTaskView, StoreError>;

    /// Creates or rotates a webhook URL for a task.
    async fn create_task_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<TaskWebhookView, StoreError>;

    /// Revokes the active webhook URL of a task.
    async fn revoke_task_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        user_id: UserId,
    ) -> Result<TaskWebhookView, StoreError>;

    /// Triggers a task by webhook token hash and JSON payload.
    async fn trigger_task_webhook(
        &self,
        token_hash: &str,
        payload: &serde_json::Value,
    ) -> Result<bool, StoreError>;

    /// Creates a revocable public share link for a task template.
    async fn create_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        task_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<TaskShareView, StoreError>;

    /// Lists share links for one task.
    async fn list_task_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<Vec<TaskShareView>, StoreError>;

    /// Revokes one task share link.
    async fn revoke_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<TaskShareView, StoreError>;

    /// Resolves a public task template snapshot.
    async fn public_task_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicTaskShareView>, StoreError>;

    /// Imports a shared task template into the caller's current space.
    async fn import_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<ScheduledTaskView, StoreError>;

    /// Lists artifacts of one session.
    async fn list_artifacts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<ArtifactView>, StoreError>;

    /// Lists recent artifacts across all accessible sessions of a space.
    async fn list_space_artifacts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<ArtifactView>, StoreError>;

    /// Loads one artifact in the caller's space.
    async fn get_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<ArtifactView, StoreError>;

    /// Returns whether the current request actor may edit an artifact.
    async fn artifact_can_write(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<bool, StoreError>;

    /// Creates an artifact in one session.
    async fn create_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        input: NewArtifactInput,
    ) -> Result<ArtifactView, StoreError>;

    /// Updates an artifact and increments its version.
    async fn update_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        patch: ArtifactPatch,
    ) -> Result<ArtifactView, StoreError>;

    /// Deletes an artifact.
    async fn delete_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Lists comments of one artifact.
    async fn list_artifact_comments(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactCommentView>, StoreError>;

    /// Adds a comment to one artifact.
    async fn create_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        body: &str,
    ) -> Result<ArtifactCommentView, StoreError>;

    /// Resolves or reopens one comment.
    async fn resolve_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
        resolved: bool,
        user_id: UserId,
    ) -> Result<ArtifactCommentView, StoreError>;

    /// Deletes one comment.
    async fn delete_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Lists the stored revisions of one artifact, newest first.
    async fn list_artifact_versions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactVersionView>, StoreError>;

    /// Restores an earlier artifact revision as a new latest version.
    async fn restore_artifact_version(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        artifact_id: Uuid,
        version: i32,
    ) -> Result<ArtifactView, StoreError>;

    /// Creates a revocable public share link for an artifact.
    async fn create_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        artifact_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ArtifactShareView, StoreError>;

    /// Mints a short-lived bearer download ticket for an artifact.
    async fn create_artifact_export(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: ArtifactExportInput<'_>,
    ) -> Result<ArtifactView, StoreError>;

    /// Resolves an unexpired artifact download ticket.
    async fn public_artifact_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<ArtifactExportDownloadView>, StoreError>;

    /// Lists share links for one artifact.
    async fn list_artifact_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactShareView>, StoreError>;

    /// Revokes one artifact share link.
    async fn revoke_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ArtifactShareView, StoreError>;

    /// Resolves a public artifact snapshot.
    async fn public_artifact_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicArtifactShareView>, StoreError>;

    /// Imports a shared artifact into a new session in the caller's space.
    async fn import_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<ImportedArtifactShareView, StoreError>;

    /// Loads the Site published for an artifact, when one exists.
    async fn get_artifact_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Option<SiteView>, StoreError>;

    /// Publishes or updates a Site from the current saved artifact.
    async fn publish_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: PublishSiteInput<'_>,
    ) -> Result<SiteView, StoreError>;

    /// Unpublishes the Site of one artifact.
    async fn unpublish_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Lists published Sites in one space.
    async fn list_sites(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SiteView>, StoreError>;

    /// Resolves a public Site snapshot by slug.
    async fn public_site(&self, slug: &str) -> Result<Option<PublicSiteView>, StoreError>;

    /// Remixes a public Site into a new session and editable artifact.
    async fn remix_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        slug: &str,
    ) -> Result<ImportedArtifactShareView, StoreError>;

    /// Applies a collaborative edit, merging stale edits against history.
    async fn apply_artifact_edit(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        edit: ArtifactCollabEdit,
    ) -> Result<ArtifactCollabResult, StoreError>;

    /// Synthesizes speech, stores it as generated media and returns its URL.
    async fn synthesize_speech(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: Option<SessionId>,
        input: SpeechInput,
    ) -> Result<SpeechClip, SpeechError>;

    /// Transcribes uploaded audio into text.
    async fn transcribe_audio(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: AudioTranscriptionInput,
    ) -> Result<String, SpeechError>;

    /// Lists generated media of one space, minting fresh library URLs.
    async fn list_generated_media(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: Option<SessionId>,
        limit: i64,
    ) -> Result<Vec<MediaItemView>, StoreError>;

    /// Lists the caller's saved prompts in one space.
    async fn list_prompts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<PromptView>, StoreError>;

    /// Creates a saved prompt for the caller.
    async fn create_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        title: &str,
        body: &str,
    ) -> Result<PromptView, StoreError>;

    /// Updates one of the caller's saved prompts.
    async fn update_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        prompt_id: Uuid,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PromptView, StoreError>;

    /// Deletes one of the caller's saved prompts.
    async fn delete_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        prompt_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Loads one run, hiding runs of other tenants and spaces.
    async fn get_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunView, StoreError>;

    /// Loads a run and all of its descendants.
    async fn run_tree(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<RunTreeNodeView>, StoreError>;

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
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<(), StoreError>;

    /// Lists the owner and explicit collaborators of a project.
    async fn list_project_members(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectMemberView>, StoreError>;

    /// Adds or updates one project collaborator.
    async fn set_project_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
        role: &str,
    ) -> Result<ProjectMemberView, StoreError>;

    /// Removes one explicit project collaborator.
    async fn remove_project_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
    ) -> Result<(), StoreError>;

    /// Creates a revocable public share link for a Project.
    async fn create_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        project_id: ProjectId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ProjectShareView, StoreError>;

    /// Lists share links for one Project.
    async fn list_project_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectShareView>, StoreError>;

    /// Revokes one Project share link.
    async fn revoke_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ProjectShareView, StoreError>;

    /// Resolves a public Project snapshot without exposing private content.
    async fn public_project_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicProjectShareView>, StoreError>;

    /// Imports a shared Project's template into the caller's current space.
    async fn import_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        token_hash: &str,
    ) -> Result<ProjectView, StoreError>;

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

    /// Counts distinct runs created by one user in one space over `[from, to)`.
    async fn count_user_runs_between(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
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

    /// Aggregates usage by model, UTC day and session creator.
    async fn usage_breakdown(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<UsageBreakdownView, StoreError>;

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
        base_url: &str,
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
        space_id: SpaceId,
        credential_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Updates endpoint, label and optionally rotates the token.
    async fn update_credential(
        &self,
        _tenant_id: TenantId,
        _credential_id: Uuid,
        _base_url: &str,
        _label: &str,
        _api_key: Option<&str>,
    ) -> Result<CredentialView, StoreError> {
        Err(StoreError::Conflict(
            "credential updates are unavailable".to_owned(),
        ))
    }

    /// Lists team and personal model configurations visible in one space.
    async fn list_model_configs(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
    ) -> Result<Vec<ModelConfigView>, StoreError> {
        Ok(Vec::new())
    }

    /// Creates a team or personal model configuration.
    async fn create_model_config(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _input: NewModelConfigInput,
    ) -> Result<ModelConfigView, StoreError> {
        Err(StoreError::Conflict(
            "model configurations are unavailable".to_owned(),
        ))
    }

    /// Updates a model configuration owned by the current space or user.
    async fn update_model_config(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _config_id: Uuid,
        _input: ModelConfigPatchInput,
    ) -> Result<ModelConfigView, StoreError> {
        Err(StoreError::Conflict(
            "model configurations are unavailable".to_owned(),
        ))
    }

    /// Revokes a model configuration owned by the current space or user.
    async fn delete_model_config(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _config_id: Uuid,
    ) -> Result<(), StoreError> {
        Err(StoreError::Conflict(
            "model configurations are unavailable".to_owned(),
        ))
    }

    /// Returns the decrypted token of an accessible configuration.
    async fn model_config_token(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _config_id: Uuid,
    ) -> Result<Option<String>, StoreError> {
        Ok(None)
    }

    /// Lists the collections of one space, newest first.
    async fn list_collections(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<CollectionView>, StoreError>;

    /// Creates a collection in one space.
    async fn create_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: Option<ProjectId>,
        name: &str,
    ) -> Result<CollectionView, StoreError>;

    /// Renames a collection in one space.
    async fn rename_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: CollectionId,
        name: &str,
    ) -> Result<CollectionView, StoreError>;

    /// Deletes a collection; its documents are detached, not deleted.
    async fn delete_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: CollectionId,
    ) -> Result<(), StoreError>;

    /// Lists the documents of one space, newest first.
    async fn list_documents(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: Option<CollectionId>,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<DocumentView>, StoreError>;

    /// Stores an uploaded document in `pending` state.
    async fn create_document(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        new: NewDocumentInput,
    ) -> Result<DocumentView, StoreError>;

    /// Deletes a document and its chunks.
    async fn delete_document(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        document_id: DocumentId,
    ) -> Result<(), StoreError>;

    /// Lists one user's personal file library.
    async fn list_user_files(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        kind: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<UserFileView>, StoreError>;

    /// Loads one personal file library item.
    async fn get_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError>;

    /// Registers uploaded file metadata.
    async fn create_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewUserFileInput,
    ) -> Result<UserFileView, StoreError>;

    /// Deletes one personal file library item.
    async fn delete_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError>;

    /// Mints a short-lived download ticket for one personal file.
    async fn create_file_export(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: FileExportInput<'_>,
    ) -> Result<UserFileView, StoreError>;

    /// Resolves an unexpired personal file download ticket.
    async fn public_file_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<FileExportDownloadView>, StoreError>;

    /// Lists the live computers of one space, newest first.
    async fn list_computers(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ComputerView>, ComputerError>;

    /// Creates a computer for the caller's space and user.
    async fn create_computer(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        owner_user_id: UserId,
        input: CreateComputer,
    ) -> Result<ComputerView, ComputerError>;

    /// Loads one computer, hiding computers of other tenants.
    async fn get_computer(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<ComputerView, ComputerError>;

    /// Deletes a computer; idempotent.
    async fn delete_computer(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<(), ComputerError>;

    /// Lists environment profiles visible to the caller.
    async fn list_environment_profiles(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        include_all: bool,
    ) -> Result<Vec<EnvironmentProfileView>, StoreError>;

    /// Loads one environment profile.
    async fn get_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<EnvironmentProfileView, StoreError>;

    /// Creates one environment profile.
    async fn create_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError>;

    /// Replaces one environment profile.
    async fn update_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError>;

    /// Deletes one environment profile.
    async fn delete_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError>;

    /// Lists the caller's personal environment-secret metadata.
    async fn list_environment_secrets(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<EnvironmentSecretView>, StoreError>;

    /// Encrypts and stores one personal environment secret.
    async fn upsert_environment_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
        value: &str,
    ) -> Result<EnvironmentSecretView, StoreError>;

    /// Deletes one personal environment secret.
    async fn delete_environment_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
    ) -> Result<(), StoreError>;

    /// Resolves and decrypts the caller's requested environment secrets.
    async fn resolve_environment_secrets(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError>;

    /// Resolves network-only secrets for the owner of one computer.
    async fn resolve_computer_network_secrets(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError>;

    /// Lists approvals requested by a run.
    async fn list_approvals(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<ApprovalView>, StoreError>;

    /// Records a user decision on an approval.
    async fn decide_approval(
        &self,
        tenant_id: TenantId,
        approval_id: ApprovalId,
        status: ApprovalStatus,
        decided_by: UserId,
    ) -> Result<ApprovalView, StoreError>;

    /// Runs the hybrid (dense + lexical, RRF fused) search of one space.
    async fn search_knowledge(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        request: KnowledgeSearchRequest,
    ) -> Result<Vec<SearchHitView>, StoreError>;

    /// Loads the source citation for one chunk.
    async fn get_citation(
        &self,
        tenant_id: TenantId,
        chunk_id: ChunkId,
    ) -> Result<CitationView, StoreError>;

    /// Lists long-term memories of a space.
    async fn list_memories(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<MemoryView>, StoreError>;

    /// Creates one memory.
    async fn create_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewMemoryInput,
    ) -> Result<MemoryView, StoreError>;

    /// Updates one memory.
    async fn update_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
        patch: MemoryPatch,
    ) -> Result<MemoryView, StoreError>;

    /// Deletes one memory.
    async fn delete_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
    ) -> Result<(), StoreError>;

    /// Lists agent definitions.
    async fn list_agents(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<AgentView>, StoreError>;

    /// Creates an agent definition.
    async fn create_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewAgentInput,
    ) -> Result<AgentView, StoreError>;

    /// Drafts an editable Agent configuration from a natural-language request.
    async fn draft_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        description: &str,
        model: Option<&str>,
    ) -> Result<AgentDraftView, AgentDraftError>;

    /// Applies a partial update to an agent definition.
    async fn update_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        patch: AgentPatch,
    ) -> Result<AgentView, StoreError>;

    /// Lists immutable revisions of one agent.
    async fn list_agent_versions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
    ) -> Result<Vec<AgentVersionView>, StoreError>;

    /// Restores an earlier revision as a new current revision.
    async fn restore_agent_version(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        version: i32,
    ) -> Result<AgentView, StoreError>;

    /// Creates a revocable public share link for an Agent.
    #[allow(clippy::too_many_arguments)]
    async fn create_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<AgentShareView, StoreError>;

    /// Lists share links for one Agent.
    async fn list_agent_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<Vec<AgentShareView>, StoreError>;

    /// Revokes one Agent share link.
    async fn revoke_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<AgentShareView, StoreError>;

    /// Resolves a public Agent profile without exposing instructions.
    async fn public_agent_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicAgentShareView>, StoreError>;

    /// Installs a shared Agent into the caller's current space.
    async fn install_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<AgentView, StoreError>;

    /// Deletes an agent definition.
    async fn delete_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
    ) -> Result<(), StoreError>;

    /// Publishes or refreshes one Agent in the public catalog.
    async fn publish_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        category: &str,
        tags: &[String],
    ) -> Result<AgentStoreListingView, StoreError>;

    /// Loads the listing managed by one source Agent, including unpublished.
    async fn get_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<Option<AgentStoreListingView>, StoreError>;

    /// Removes one Agent from the public catalog.
    async fn unpublish_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<AgentStoreListingView, StoreError>;

    /// Searches published Agent Store listings.
    async fn list_agent_store(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        filter: AgentStoreFilter,
    ) -> Result<Vec<AgentStoreListingView>, StoreError>;

    /// Loads one published Agent Store listing.
    async fn get_public_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError>;

    /// Loads one published Agent Store listing without caller context.
    async fn get_public_agent_store_listing_anonymous(
        &self,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError>;

    /// Installs one published listing into the caller's current space.
    async fn install_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError>;

    /// Applies a newer internal-market version to an installed Agent.
    async fn update_agent_store_installation(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        Err(StoreError::Conflict(
            "Agent updates are not available in this backend".to_owned(),
        ))
    }

    /// Returns the field-level upstream changes for an installed Agent.
    async fn preview_agent_store_installation_update(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _listing_id: AgentListingId,
    ) -> Result<agent_store::AgentUpdatePreview, StoreError> {
        Err(StoreError::Conflict(
            "Agent update previews are not available in this backend".to_owned(),
        ))
    }

    /// Saves an upstream update as a new local copy.
    async fn save_agent_store_update_copy(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _user_id: UserId,
        _listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        Err(StoreError::Conflict(
            "Agent update copies are not available in this backend".to_owned(),
        ))
    }

    /// Adds or removes one listing from the caller's favorites.
    async fn set_agent_store_favorite(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        listing_id: AgentListingId,
        favorite: bool,
    ) -> Result<bool, StoreError>;

    /// Loads daily creator analytics for one source Agent listing.
    async fn get_agent_store_analytics(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
        days: i64,
    ) -> Result<AgentStoreAnalyticsView, StoreError>;

    /// Starts an OAuth authorization-code flow for one Agent Action.
    async fn start_agent_action_oauth(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
        redirect_uri: &str,
    ) -> Result<AgentActionOAuthStart, AgentActionOAuthError>;

    /// Completes the public OAuth callback by exchanging the code for tokens.
    async fn complete_agent_action_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<AgentActionOAuthCompletion, AgentActionOAuthError>;

    /// Removes the caller's stored OAuth grant for one Agent Action.
    async fn disconnect_agent_action_oauth(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
    ) -> Result<AgentView, StoreError>;

    /// Lists MCP servers registered in a space.
    async fn list_mcp_servers(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<McpServerView>, StoreError>;

    /// Registers an MCP server, sealing its optional bearer token.
    async fn create_mcp_server(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: NewMcpServerInput,
    ) -> Result<McpServerView, StoreError>;

    /// Updates an MCP server.
    async fn update_mcp_server(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        patch: McpServerPatchInput,
    ) -> Result<McpServerView, StoreError>;

    /// Deletes an MCP server.
    async fn delete_mcp_server(
        &self,
        tenant_id: TenantId,
        id: McpServerId,
    ) -> Result<(), StoreError>;

    /// Calls one MCP tool on behalf of an interactive MCP App Widget.
    async fn call_mcp_app_tool(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
        arguments: serde_json::Value,
        approved: bool,
    ) -> Result<serde_json::Value, McpAppCallError>;

    /// Starts an OAuth authorization-code flow for one MCP server.
    async fn start_mcp_oauth(
        &self,
        input: McpOAuthStartInput<'_>,
    ) -> Result<McpOAuthStart, McpOAuthError>;

    /// Completes the public OAuth callback by exchanging the code for tokens.
    async fn complete_mcp_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<McpOAuthCompletion, McpOAuthError>;

    /// Removes the stored OAuth token while keeping the server metadata.
    async fn disconnect_mcp_oauth(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
    ) -> Result<McpServerView, StoreError>;

    /// Marks one OAuth account as the default for an MCP server.
    async fn set_default_mcp_oauth_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError>;

    /// Removes one OAuth account while keeping the remaining connections.
    async fn disconnect_mcp_oauth_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError>;

    /// Returns the caller's GitHub connection state in the current space.
    async fn get_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError>;

    /// Validates and stores the caller's GitHub access token.
    async fn connect_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitHubConnectionView, GitHubConnectionError>;

    /// Removes the caller's GitHub access token.
    async fn disconnect_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError>;

    /// Loads the caller's redacted GitLab connection.
    async fn get_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError>;

    /// Validates, encrypts, and stores a personal GitLab token.
    async fn connect_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitLabConnectionView, GitLabConnectionError>;

    /// Deletes the caller's GitLab connection.
    async fn disconnect_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError>;

    /// Lists managed lifecycle hooks in a space.
    async fn list_agent_hooks(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<AgentHookView>, StoreError>;

    /// Creates one managed lifecycle hook.
    async fn create_agent_hook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError>;

    /// Replaces one managed lifecycle hook.
    async fn update_agent_hook(
        &self,
        tenant_id: TenantId,
        id: Uuid,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError>;

    /// Deletes one managed lifecycle hook.
    async fn delete_agent_hook(&self, tenant_id: TenantId, id: Uuid) -> Result<(), StoreError>;

    /// Lists imported skills.
    async fn list_skills(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SkillView>, StoreError>;

    /// Atomically imports one or more skills.
    async fn import_skills(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        inputs: Vec<NewSkillInput>,
    ) -> Result<Vec<SkillView>, StoreError>;

    /// Updates one skill in the caller's space.
    async fn update_skill(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: SkillId,
        patch: SkillPatchInput,
    ) -> Result<SkillView, StoreError>;

    /// Deletes a skill.
    async fn delete_skill(&self, tenant_id: TenantId, id: SkillId) -> Result<(), StoreError>;

    /// Reads the space model policy.
    async fn get_space_settings(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<SpaceSettingsView, StoreError>;

    /// Reads only the workspace network allowlist for request admission.
    async fn get_space_ip_allowlist(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<String>, StoreError>;

    /// Replaces the space model policy.
    #[allow(clippy::too_many_arguments)]
    async fn update_space_settings(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        allowed_models: Option<Vec<String>>,
        allowed_ip_cidrs: Option<Vec<String>>,
        retention_days: Option<Option<i32>>,
        run_quota_per_day: Option<Option<i32>>,
        member_run_quota_per_day: Option<Option<i32>>,
        legal_hold: Option<bool>,
        legal_hold_reason: Option<&str>,
        default_model: Option<Option<String>>,
        workspace_instructions: Option<&str>,
    ) -> Result<SpaceSettingsView, StoreError>;

    /// Updates the workspace embedding and speech model references.
    async fn update_workspace_models(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _embedding_model: Option<Option<String>>,
        _speech_model: Option<Option<String>>,
        _transcription_model: Option<Option<String>>,
    ) -> Result<SpaceSettingsView, StoreError> {
        Err(StoreError::Conflict(
            "workspace model settings are unavailable".to_owned(),
        ))
    }

    /// Updates Agent Store browsing and publishing controls.
    async fn update_agent_store_policy(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        browsing_enabled: Option<bool>,
        publishing_enabled: Option<bool>,
    ) -> Result<SpaceSettingsView, StoreError>;

    /// Lists the verified-domain policies of one workspace.
    async fn list_workspace_domains(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<WorkspaceDomainView>, StoreError>;

    /// Creates a pending workspace domain.
    async fn create_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        domain: &str,
        auto_join_role: lanting_authz::Role,
    ) -> Result<WorkspaceDomainView, StoreError>;

    /// Loads one workspace domain.
    async fn get_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<WorkspaceDomainView, StoreError>;

    /// Marks one workspace domain verified.
    async fn mark_workspace_domain_verified(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
        token: &str,
    ) -> Result<WorkspaceDomainView, StoreError>;

    /// Deletes one workspace domain.
    async fn delete_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError>;

    /// Reads the workspace audit webhook without exposing its secret.
    async fn get_audit_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError>;

    /// Creates or updates the workspace audit webhook.
    async fn update_audit_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        enabled: bool,
        endpoint: &str,
    ) -> Result<AuditWebhookView, StoreError>;

    /// Rotates the workspace audit webhook signing secret.
    async fn rotate_audit_webhook_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError>;

    /// Records one authorized action in the audit trail.
    async fn record_audit(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        action: &str,
    ) -> Result<(), StoreError>;

    /// Cancels all non-terminal descendants of a run.
    async fn cancel_descendants(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<RunId>, StoreError>;

    /// Creates a PAT and returns its plaintext once.
    async fn create_pat(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        role: lanting_authz::Role,
        name: &str,
        scopes: Vec<String>,
    ) -> Result<PatView, StoreError>;

    /// Lists PATs of a space.
    async fn list_pats(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<PatView>, StoreError>;

    /// Revokes one PAT.
    async fn revoke_pat(&self, tenant_id: TenantId, id: Uuid) -> Result<(), StoreError>;

    /// Lists non-human service accounts in a space.
    async fn list_service_accounts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ServiceAccountView>, StoreError>;

    /// Loads one service account by id.
    async fn get_service_account(
        &self,
        tenant_id: TenantId,
        id: Uuid,
    ) -> Result<ServiceAccountView, StoreError>;

    /// Creates one service account with an explicit workspace role.
    async fn create_service_account(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        name: &str,
        role: lanting_authz::Role,
    ) -> Result<ServiceAccountView, StoreError>;

    /// Enables or disables a service account, revoking tokens when disabled.
    async fn set_service_account_enabled(
        &self,
        tenant_id: TenantId,
        id: Uuid,
        enabled: bool,
    ) -> Result<ServiceAccountView, StoreError>;

    /// Deletes a service account and revokes all of its tokens.
    async fn delete_service_account(&self, tenant_id: TenantId, id: Uuid)
    -> Result<(), StoreError>;

    /// Lists token metadata for one service account.
    async fn list_service_account_tokens(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        service_account_id: Uuid,
    ) -> Result<Vec<ServiceAccountTokenView>, StoreError>;

    /// Creates one expiring service-account token and returns its plaintext once.
    #[allow(clippy::too_many_arguments)]
    async fn create_service_account_token(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        service_account_id: Uuid,
        name: &str,
        scopes: Vec<String>,
        expires_at: DateTime<Utc>,
    ) -> Result<ServiceAccountTokenView, StoreError>;

    /// Permanently revokes one service-account token.
    async fn revoke_service_account_token(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        service_account_id: Uuid,
        token_id: Uuid,
    ) -> Result<ServiceAccountTokenView, StoreError>;

    /// Authenticates a plaintext PAT.
    async fn authenticate_pat(
        &self,
        token: &str,
    ) -> Result<Option<lanting_auth::Principal>, StoreError>;

    /// Authenticates a PAT for SCIM directory operations.
    async fn authenticate_scim_token(
        &self,
        token: &str,
    ) -> Result<Option<ScimTokenAuth>, StoreError>;

    /// Lists active and retained inactive SCIM identities in a space.
    async fn list_scim_users(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ScimUserView>, StoreError>;

    /// Loads one SCIM identity by its local user id.
    async fn get_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<ScimUserView, StoreError>;

    /// Provisions a user and optionally grants space access.
    #[allow(clippy::too_many_arguments)]
    async fn create_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        external_id: Option<&str>,
        user_name: &str,
        display_name: &str,
        active: bool,
    ) -> Result<ScimUserView, StoreError>;

    /// Applies a SCIM profile or activation update.
    async fn update_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        update: ScimUserUpdate,
    ) -> Result<ScimUserView, StoreError>;

    /// Loads the current user's workspace memberships.
    async fn me(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
    ) -> Result<MeView, StoreError>;

    /// Updates the authenticated user's display name and/or preferences.
    async fn update_me(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
        display_name: Option<&str>,
        preferences: Option<serde_json::Value>,
    ) -> Result<MeView, StoreError>;

    /// Loads the caller's public builder profile.
    async fn get_builder_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<BuilderProfileView, StoreError>;

    /// Saves the caller's public builder name and website.
    async fn update_builder_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        display_name: &str,
        website_url: Option<&str>,
        domain: Option<&str>,
    ) -> Result<BuilderProfileView, StoreError>;

    /// Marks the caller's pending builder domain verification as complete.
    async fn mark_builder_domain_verified(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        token: &str,
    ) -> Result<BuilderProfileView, StoreError>;

    /// Loads the caller's public profile configuration and selectable Sites.
    async fn get_my_public_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<MyPublicProfileView, StoreError>;

    /// Saves the caller's public profile slug, biography and visibility.
    async fn update_my_public_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        slug: &str,
        bio: &str,
        is_public: bool,
    ) -> Result<MyPublicProfileView, StoreError>;

    /// Adds one caller-owned published Site to the profile showcase.
    async fn add_my_public_profile_site(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError>;

    /// Removes one Site from the profile showcase.
    async fn remove_my_public_profile_site(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError>;

    /// Resolves an explicitly public profile by slug.
    async fn public_profile(&self, slug: &str) -> Result<Option<PublicProfileView>, StoreError>;

    /// Exports the caller's personal data in one space without secrets.
    async fn export_my_data(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<serde_json::Value, StoreError>;

    /// Previews an import without changing stored data.
    async fn preview_workspace_import(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: &WorkspaceImportInput,
    ) -> Result<WorkspaceImportPreview, StoreError>;

    /// Imports supported setup and recent chats without overwriting existing items.
    async fn import_workspace(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: WorkspaceImportInput,
    ) -> Result<WorkspaceImportResult, StoreError>;

    /// Deletes the caller's account unless they are the last owner of a space.
    async fn delete_my_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<(), StoreError>;

    /// Lists the caller's spaces.
    async fn list_spaces(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<MembershipView>, StoreError>;

    /// Creates a space and makes the caller its owner.
    async fn create_space(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        input: CreateSpaceInput,
    ) -> Result<MembershipView, StoreError>;

    /// Updates a space's basic information and hierarchy.
    async fn update_space(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: UpdateSpaceInput,
    ) -> Result<SpaceView, StoreError>;

    /// Deletes a space.
    async fn delete_space(&self, tenant_id: TenantId, space_id: SpaceId) -> Result<(), StoreError>;

    /// Lists the members of one space.
    async fn list_members(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<MemberView>, StoreError>;

    /// Changes a member's role while protecting the last owner.
    async fn update_member_role(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        role: lanting_authz::Role,
    ) -> Result<MemberView, StoreError>;

    /// Removes a member while protecting the last owner.
    async fn remove_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<(), StoreError>;

    /// Creates a one-time invitation.
    #[allow(clippy::too_many_arguments)]
    async fn create_invitation(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by: UserId,
        email: &str,
        role: lanting_authz::Role,
    ) -> Result<CreatedInvitationView, StoreError>;

    /// Lists invitations of one space.
    async fn list_invitations(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<InvitationView>, StoreError>;

    /// Revokes one invitation.
    async fn revoke_invitation(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        invitation_id: Uuid,
    ) -> Result<(), StoreError>;

    /// Accepts an invitation for the authenticated identity.
    async fn accept_invitation(
        &self,
        identity: &lanting_auth::AuthenticatedIdentity,
        token: &str,
    ) -> Result<MeView, StoreError>;

    /// Records assertion replay protection, provisions a SAML identity and
    /// mints a one-time authorization code. Returns `None` for a replay.
    async fn complete_saml_login(
        &self,
        input: SamlLoginCompletion,
    ) -> Result<Option<UserId>, StoreError>;

    /// Atomically consumes an unexpired SAML authorization code.
    async fn consume_saml_auth_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<SamlAuthCodeRow>, StoreError>;

    /// Persists a pending SP-initiated SAML login request.
    async fn create_saml_auth_request(
        &self,
        input: SamlAuthRequestInput,
    ) -> Result<SamlAuthRequestRow, StoreError>;

    /// Atomically consumes an unexpired pending SAML login request.
    async fn consume_saml_auth_request(
        &self,
        relay_state: &str,
    ) -> Result<Option<SamlAuthRequestRow>, StoreError>;

    /// Lists recent audit events of one space.
    async fn list_audit_events(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError>;

    /// Lists audit events with optional time/action filters.
    async fn list_audit_events_filtered(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        action: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError>;

    /// Readiness probe for backing storage.
    async fn ready(&self) -> Result<(), StoreError>;
}

/// [`Backend`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgBackend {
    store: Store,
    model: String,
    cipher: Option<Cipher>,
    model_resolver: ModelResolver,
    computers: Arc<ComputerManager>,
    github_api_url: String,
    gitlab_api_url: String,
}

impl PgBackend {
    async fn begin(&self, tenant_id: TenantId) -> Result<TenantTx<'_>, StoreError> {
        if let Some(actor) = current_actor()
            && actor.tenant_id == tenant_id
        {
            let unlock_hash = current_locked_chat_unlock_hash();
            return self
                .store
                .begin_user_with_unlock(
                    tenant_id,
                    actor.user_id,
                    actor.role,
                    unlock_hash.as_deref(),
                )
                .await;
        }
        self.store.begin_tenant(tenant_id).await
    }

    fn new_locked_chat_unlock() -> (String, String) {
        let token = format!(
            "{:032x}{:032x}",
            Uuid::new_v4().as_u128(),
            Uuid::new_v4().as_u128()
        );
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        (token, hash)
    }

    fn decrypt_environment_secrets(
        &self,
        rows: Vec<lanting_store::EnvironmentSecretValue>,
    ) -> Result<BTreeMap<String, String>, StoreError> {
        if rows.is_empty() {
            return Ok(BTreeMap::new());
        }
        let cipher = self
            .cipher
            .as_ref()
            .ok_or_else(|| StoreError::Crypto("LANTING_MASTER_KEY is not configured".to_owned()))?;
        let mut resolved = BTreeMap::new();
        for row in rows {
            let plaintext = cipher
                .decrypt(&row.ciphertext, &row.nonce)
                .map_err(|err| StoreError::Crypto(err.to_string()))?;
            let value = String::from_utf8(plaintext)
                .map_err(|_| StoreError::Crypto("environment secret is not UTF-8".to_owned()))?;
            resolved.insert(row.name, value);
        }
        Ok(resolved)
    }

    /// Wraps a [`Store`]. Model providers and embeddings are resolved from
    /// workspace settings in the database.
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

        let model_resolver = ModelResolver::new(store.clone(), cipher.clone());

        // The Docker runtime is constructed lazily: without a daemon socket
        // the gateway still starts and `POST /computers` answers a runtime
        // error instead of refusing to boot.
        let computers = Arc::new(
            ComputerManager::new(
                Arc::new(PgComputerStore::new(store.clone())),
                runtime_from_env(),
            )
            .with_quota(max_computers_per_space_from_env()),
        );
        tracing::info!(
            max_computers_per_space = max_computers_per_space_from_env(),
            "remote computer quota"
        );

        Self {
            store,
            model: String::new(),
            cipher,
            model_resolver,
            computers,
            github_api_url: github_api_url_from_env(),
            gitlab_api_url: gitlab_api_url_from_env(),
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
        self.cipher = cipher.clone();
        self.model_resolver = ModelResolver::new(self.store.clone(), cipher);
        self
    }

    /// Replaces the GitHub REST API base URL.
    pub fn with_github_api_url(mut self, api_base_url: impl Into<String>) -> Self {
        self.github_api_url = api_base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Replaces the GitLab REST API base URL.
    pub fn with_gitlab_api_url(mut self, api_base_url: impl Into<String>) -> Self {
        self.gitlab_api_url = api_base_url.into().trim_end_matches('/').to_owned();
        self
    }

    async fn resolve_run_config(
        &self,
        tx: &mut TenantTx<'_>,
        space_id: SpaceId,
        project_id: Option<ProjectId>,
        options: RunOptions,
    ) -> Result<(Option<AgentId>, String, Option<serde_json::Value>), StoreError> {
        let actor_user_id = options.actor_user_id;
        let requested_knowledge_collections =
            knowledge_collections_from_budget(options.budget.as_ref())?;
        let agent = match options.agent_id {
            Some(agent_id) => {
                let agent = agents::get(tx, agent_id).await?;
                if agent.space_id != space_id {
                    return Err(StoreError::not_found("agent", agent_id));
                }
                if agent.visibility == "private" && agent.created_by_user_id != actor_user_id {
                    return Err(StoreError::not_found("agent", agent_id));
                }
                if !agent.enabled {
                    return Err(StoreError::Conflict(format!(
                        "agent {} is disabled",
                        agent.name
                    )));
                }
                Some(agent)
            }
            None => None,
        };
        for collection_id in &requested_knowledge_collections {
            if !collections::exists_in_space(tx, space_id, *collection_id).await? {
                return Err(StoreError::not_found("collection", collection_id));
            }
        }
        if let Some(agent) = agent.as_ref()
            && !requested_knowledge_collections.is_empty()
            && !agent.knowledge_collection_ids.is_empty()
            && requested_knowledge_collections
                .iter()
                .any(|id| !agent.knowledge_collection_ids.contains(&id.into_inner()))
        {
            return Err(StoreError::Conflict(format!(
                "knowledge collections selected for this run must be attached to agent {}",
                agent.name
            )));
        }
        let project_model = match project_id {
            Some(project_id) => projects::get(tx, project_id).await?.default_model,
            None => None,
        };
        let settings = integrations::get_space_settings(tx, space_id).await?;
        let selected_model = select_run_model(
            options.model,
            agent.as_ref().map(|agent| agent.model.clone()),
            project_model,
            settings.default_model.clone(),
            &self.model,
        );
        if selected_model.trim().is_empty() {
            return Err(StoreError::Conflict(
                "model_configuration_required: no chat model is configured for this workspace"
                    .to_owned(),
            ));
        }
        let reference =
            lanting_provider::parse_model_reference(&selected_model).ok_or_else(|| {
                StoreError::Conflict(
                "model_configuration_unavailable: model selection must reference a configured model"
                    .to_owned(),
            )
            })?;
        if let lanting_provider::ModelReference::Config { id: config_id, .. } = reference {
            if !lanting_store::model_configs::is_accessible(tx, config_id, space_id, actor_user_id)
                .await?
            {
                return Err(StoreError::Conflict(
                    "model configuration is not accessible in this space".to_owned(),
                ));
            }
        } else if !model_is_allowed(&settings.allowed_models, &selected_model) {
            return Err(StoreError::Conflict(format!(
                "model {selected_model} is not allowed in this space"
            )));
        }
        let budget = merge_run_budget(
            agent.as_ref().map(|agent| agent.budget.clone()),
            options.budget,
        );
        if let Some(selections) = budget
            .as_ref()
            .and_then(|budget| budget.get("mcp_accounts"))
            .and_then(serde_json::Value::as_object)
        {
            let user_id = actor_user_id.ok_or_else(|| {
                StoreError::Conflict(
                    "MCP account overrides require an authenticated run user".to_owned(),
                )
            })?;
            for (server_id, connection_id) in selections {
                let server_id: McpServerId = server_id.parse().map_err(|_| {
                    StoreError::Conflict("invalid MCP server identifier".to_owned())
                })?;
                let connection_id = connection_id
                    .as_str()
                    .and_then(|value| value.parse::<Uuid>().ok())
                    .ok_or_else(|| {
                        StoreError::Conflict("invalid MCP account identifier".to_owned())
                    })?;
                let server = integrations::get_mcp_server(tx, server_id).await?;
                if server.space_id != space_id
                    || !StoredOAuth::from_value(&server.oauth).enabled
                    || integrations::get_mcp_user_oauth_account(
                        tx,
                        server_id,
                        user_id,
                        connection_id,
                    )
                    .await?
                    .is_none()
                {
                    return Err(StoreError::not_found("mcp_oauth_connection", connection_id));
                }
            }
        }
        Ok((agent.map(|agent| agent.id), selected_model, budget))
    }

    async fn resolve_agent_draft_provider(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        selector: &str,
    ) -> Result<Arc<dyn ModelProvider>, AgentDraftError> {
        let actor_user_id = current_actor()
            .filter(|actor| actor.tenant_id == tenant_id)
            .map(|actor| actor.user_id);
        self.model_resolver
            .resolve_reference(
                tenant_id,
                space_id,
                actor_user_id,
                selector,
                ModelRole::Chat,
            )
            .await
            .map(|resolved| resolved.provider)
            .map_err(|err| match err {
                ModelResolutionError::Credential(message) => AgentDraftError::Credential(message),
                other => AgentDraftError::NotConfigured(format!("{}: {other}", other.code())),
            })
    }

    async fn resolve_mcp_app_oauth_token(
        &self,
        tenant_id: TenantId,
        server_id: McpServerId,
        user_id: UserId,
        connection_id: Uuid,
        metadata: &StoredOAuth,
        user_oauth: &serde_json::Value,
    ) -> Result<String, McpAppCallError> {
        let mut stored = metadata.clone();
        stored.clear_tokens();
        stored.copy_tokens_from(&StoredOAuth::from_value(user_oauth));
        if !stored.connected() {
            return Err(McpAppCallError::OAuthRequired(
                "connect this MCP server for the current account before using the Widget"
                    .to_owned(),
            ));
        }
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            McpAppCallError::Credential(
                "LANTING_MASTER_KEY is unavailable for MCP OAuth decryption".to_owned(),
            )
        })?;
        let access_token = decrypt_oauth_field(
            cipher,
            stored.access_token_ciphertext.as_deref().ok_or_else(|| {
                McpAppCallError::Credential("MCP OAuth access token is missing".to_owned())
            })?,
            stored.access_token_nonce.as_deref().ok_or_else(|| {
                McpAppCallError::Credential("MCP OAuth access token nonce is missing".to_owned())
            })?,
        )
        .map_err(|err| McpAppCallError::Credential(err.to_string()))?;
        let now = Utc::now().timestamp();
        let expiring = stored
            .expires_at
            .is_some_and(|expires_at| expires_at <= now + 60);
        if !expiring {
            return Ok(access_token);
        }
        let refresh_token = match (
            stored.refresh_token_ciphertext.as_deref(),
            stored.refresh_token_nonce.as_deref(),
        ) {
            (Some(ciphertext), Some(nonce)) => Some(
                decrypt_oauth_field(cipher, ciphertext, nonce)
                    .map_err(|err| McpAppCallError::Credential(err.to_string()))?,
            ),
            _ => None,
        };
        let Some(refresh_token) = refresh_token else {
            return Err(McpAppCallError::OAuthRequired(
                "the MCP OAuth token expired and has no refresh token".to_owned(),
            ));
        };
        let metadata = stored_oauth_metadata(&stored)
            .map_err(|err| McpAppCallError::Credential(err.to_string()))?;
        let client_id = stored.client_id.clone().ok_or_else(|| {
            McpAppCallError::Credential("MCP OAuth client id is missing".to_owned())
        })?;
        let client_secret = match (
            stored.client_secret_ciphertext.as_deref(),
            stored.client_secret_nonce.as_deref(),
        ) {
            (Some(ciphertext), Some(nonce)) => Some(
                decrypt_oauth_field(cipher, ciphertext, nonce)
                    .map_err(|err| McpAppCallError::Credential(err.to_string()))?,
            ),
            _ => None,
        };
        let token = oauth::refresh_access_token(
            &metadata,
            &client_id,
            client_secret.as_deref(),
            stored.token_endpoint_auth_method.as_deref(),
            &refresh_token,
        )
        .await
        .map_err(|err| McpAppCallError::Protocol(format!("MCP OAuth refresh failed: {err}")))?;
        let refreshed = token.access_token.clone();
        apply_oauth_token(cipher, &mut stored, token)
            .map_err(|err| McpAppCallError::Credential(err.to_string()))?;
        let mut tx = self.begin(tenant_id).await?;
        integrations::set_mcp_user_oauth_account_tokens(
            &mut tx,
            server_id,
            user_id,
            connection_id,
            &stored.tokens_only().to_value(),
        )
        .await?;
        tx.commit().await?;
        Ok(refreshed)
    }

    async fn speech_model(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        role: ModelRole,
    ) -> Result<lanting_model_resolver::ResolvedModel, SpeechError> {
        let actor_user_id = current_actor()
            .filter(|actor| actor.tenant_id == tenant_id)
            .map(|actor| actor.user_id);
        self.model_resolver
            .resolve_role(tenant_id, space_id, actor_user_id, role)
            .await
            .map_err(|err| match err {
                ModelResolutionError::Credential(message) => SpeechError::Credential(message),
                _other => SpeechError::NotConfigured,
            })
    }
}

/// Database-backed OIDC membership resolver used by [`AuthState`].
#[derive(Clone)]
pub struct PgPrincipalResolver {
    store: Store,
}

impl PgPrincipalResolver {
    /// Creates a resolver over the shared database store.
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

async fn auto_join_membership(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    identity: &AuthenticatedIdentity,
    requested_space: Option<SpaceId>,
) -> Result<Option<MembershipRow>, StoreError> {
    if !identity.email_verified {
        return Ok(None);
    }
    let Some(email) = identity.email.as_deref().map(str::trim) else {
        return Ok(None);
    };
    let Some((_, raw_domain)) = email.rsplit_once('@') else {
        return Ok(None);
    };
    let domain = raw_domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() {
        return Ok(None);
    }
    let Some(candidate) =
        workspace_domains::auto_join_candidate(tx, &domain, requested_space).await?
    else {
        return Ok(None);
    };
    let inserted =
        memberships::insert_if_absent(tx, candidate.space_id, user_id, candidate.auto_join_role)
            .await?;
    if inserted {
        audit::record(
            tx,
            candidate.space_id,
            user_id,
            "membership.auto_join",
            &candidate.id.to_string(),
            Some(serde_json::json!({
                "domain": candidate.domain,
                "role": candidate.auto_join_role.as_db(),
            })),
        )
        .await?;
    }
    memberships::get(tx, candidate.space_id, user_id)
        .await?
        .map(Some)
        .ok_or_else(|| StoreError::not_found("membership", user_id))
}

#[async_trait]
impl PrincipalResolver for PgPrincipalResolver {
    async fn resolve(
        &self,
        identity: &AuthenticatedIdentity,
        requested_space: Option<SpaceId>,
    ) -> Result<Principal, AuthError> {
        if identity.is_dev {
            return Err(AuthError::Misconfigured);
        }
        let mut tx = self
            .store
            .begin_tenant(identity.tenant_id)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        let user = identities::find_user(&mut tx, &identity.issuer, &identity.subject)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?
            .ok_or(AuthError::MembershipRequired)?;
        let rows = memberships::list_for_user(&mut tx, user.id)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        let membership = match requested_space {
            Some(space_id) => match rows.into_iter().find(|row| row.space_id == space_id) {
                Some(row) => row,
                None => auto_join_membership(&mut tx, user.id, identity, Some(space_id))
                    .await
                    .map_err(|_| AuthError::ProviderUnavailable)?
                    .ok_or(AuthError::Forbidden)?,
            },
            None => match rows.into_iter().next() {
                Some(row) => row,
                None => auto_join_membership(&mut tx, user.id, identity, None)
                    .await
                    .map_err(|_| AuthError::ProviderUnavailable)?
                    .ok_or(AuthError::MembershipRequired)?,
            },
        };
        tx.commit()
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        Ok(Principal {
            tenant_id: identity.tenant_id,
            space_id: membership.space_id,
            user_id: user.id,
            role: membership.role,
        })
    }
}

/// Database-backed resolver for opaque service-account access tokens.
#[derive(Clone)]
pub struct PgAccessTokenResolver {
    store: Store,
}

impl PgAccessTokenResolver {
    /// Creates a resolver over the shared database store.
    pub fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl AccessTokenResolver for PgAccessTokenResolver {
    async fn resolve(
        &self,
        token: &str,
        requested_space: Option<SpaceId>,
    ) -> Result<Option<Principal>, AuthError> {
        if token.starts_with(SESSION_TOKEN_PREFIX) {
            let Some((session, status)) = local_auth::lookup_session(&self.store, token)
                .await
                .map_err(|_| AuthError::ProviderUnavailable)?
            else {
                return Ok(None);
            };
            if status.must_change_password {
                return Err(AuthError::PasswordChangeRequired);
            }
            let mut tx = self
                .store
                .begin_tenant(session.tenant_id)
                .await
                .map_err(|_| AuthError::ProviderUnavailable)?;
            let rows = memberships::list_for_user(&mut tx, session.user_id)
                .await
                .map_err(|_| AuthError::ProviderUnavailable)?;
            tx.commit()
                .await
                .map_err(|_| AuthError::ProviderUnavailable)?;
            let membership = match requested_space {
                Some(space_id) => rows.into_iter().find(|row| row.space_id == space_id),
                None => rows.into_iter().next(),
            };
            let Some(membership) = membership else {
                return if requested_space.is_some() {
                    Err(AuthError::Forbidden)
                } else {
                    Err(AuthError::MembershipRequired)
                };
            };
            return Ok(Some(Principal {
                tenant_id: session.tenant_id,
                space_id: membership.space_id,
                user_id: session.user_id,
                role: membership.role,
            }));
        }
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        let account = self
            .store
            .lookup_service_account_token(&hash)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        Ok(account
            .filter(|account| requested_space.is_none_or(|requested| requested == account.space_id))
            .map(|account| Principal {
                tenant_id: account.tenant_id,
                space_id: account.space_id,
                user_id: account.user_id,
                role: account.role,
            }))
    }

    async fn identity(&self, token: &str) -> Result<Option<AuthenticatedIdentity>, AuthError> {
        if !token.starts_with(SESSION_TOKEN_PREFIX) {
            return Ok(None);
        }
        let Some((session, _)) = local_auth::lookup_session(&self.store, token)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?
        else {
            return Ok(None);
        };
        let mut tx = self
            .store
            .begin_tenant(session.tenant_id)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        let user = users::get(&mut tx, session.user_id)
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        tx.commit()
            .await
            .map_err(|_| AuthError::ProviderUnavailable)?;
        Ok(Some(AuthenticatedIdentity {
            tenant_id: session.tenant_id,
            user_id: session.user_id,
            issuer: "local".to_owned(),
            subject: session.user_id.to_string(),
            email: Some(user.email),
            email_verified: true,
            display_name: Some(user.display_name),
            is_dev: false,
        }))
    }
}

fn session_view(row: lanting_store::SessionRow) -> SessionView {
    SessionView {
        id: row.id,
        title: row.title,
        pinned: row.pinned,
        archived: row.archived,
        temporary: row.temporary,
        group_chat: row.group_chat,
        project_id: row.project_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn participant_view(row: sessions::SessionParticipant) -> SessionParticipantView {
    SessionParticipantView {
        user_id: row.user_id,
        display_name: row.display_name,
        email: row.email,
        role: row.role,
    }
}

fn read_cursor_view(row: group_chat::SessionReadCursor) -> SessionReadCursorView {
    SessionReadCursorView {
        user_id: row.user_id,
        last_read_message_id: row.last_read_message_id,
        read_at: row.read_at,
    }
}

fn pulse_view(row: lanting_store::PulseDigestRow) -> PulseDigestView {
    PulseDigestView {
        id: row.id,
        title: row.title,
        summary: row.summary,
        items: serde_json::from_value(row.items).unwrap_or_default(),
        created_at: row.created_at,
        read_at: row.read_at,
    }
}

fn notification_view(row: lanting_store::NotificationRow) -> NotificationView {
    NotificationView {
        id: row.id,
        kind: row.kind,
        title: row.title,
        body: row.body,
        link: row.link,
        read_at: row.read_at,
        created_at: row.created_at,
    }
}

fn session_family_view(row: lanting_store::SessionRow) -> SessionFamilyView {
    SessionFamilyView {
        id: row.id,
        title: row.title,
        parent_session_id: row.parent_session_id,
        branch_point_message_id: row.branch_point_message_id,
        branch_point_index: row.branch_point_index,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn prompt_view(row: lanting_store::PromptTemplateRow) -> PromptView {
    PromptView {
        id: row.id,
        title: row.title,
        body: row.body,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn feedback_view(row: lanting_store::MessageFeedbackRow) -> MessageFeedbackView {
    MessageFeedbackView {
        message_id: row.message_id,
        rating: if row.rating > 0 {
            "up".to_owned()
        } else {
            "down".to_owned()
        },
        reason: row.reason,
        updated_at: row.updated_at,
    }
}

fn share_view(row: lanting_store::SessionShareRow) -> SessionShareView {
    SessionShareView {
        id: row.id,
        session_id: row.session_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn task_webhook_view(row: &lanting_store::TaskWebhookRow) -> TaskWebhookView {
    TaskWebhookView {
        task_id: row.task_id,
        configured: row.revoked_at.is_none(),
        created_at: Some(row.created_at),
        last_triggered_at: row.last_triggered_at,
    }
}

fn task_share_view(row: lanting_store::TaskShareRow) -> TaskShareView {
    TaskShareView {
        id: row.id,
        task_id: row.task_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn public_task_share_view(
    share: &lanting_store::TaskShareRow,
    task: &lanting_store::ScheduledTaskRow,
) -> PublicTaskShareView {
    PublicTaskShareView {
        id: share.id,
        name: task.name.clone(),
        prompt: task.prompt.clone(),
        model: task.model.clone(),
        schedule_kind: task.schedule_kind.clone(),
        interval_minutes: task.interval_minutes,
        timezone: task.timezone.clone(),
        run_time: task.run_time.map(|time| time.format("%H:%M").to_string()),
        weekdays: task
            .weekdays
            .iter()
            .filter_map(|day| u8::try_from(*day).ok())
            .collect(),
        day_of_month: task.day_of_month.and_then(|day| u8::try_from(day).ok()),
        run_at: task.run_at,
        expires_at: share.expires_at,
        created_at: share.created_at,
    }
}

fn task_webhook_prompt(prompt: &str, payload: &serde_json::Value) -> String {
    if payload.is_null() {
        return prompt.to_owned();
    }
    let rendered = match payload {
        serde_json::Value::String(value) => value.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| "{}".to_owned()),
    };
    if prompt.contains("{{payload}}") || prompt.contains("{{data}}") {
        return prompt
            .replace("{{payload}}", &rendered)
            .replace("{{data}}", &rendered);
    }
    format!("{prompt}\n\nWebhook payload:\n{rendered}")
}

fn task_view(
    row: lanting_store::ScheduledTaskRow,
    webhook: Option<&lanting_store::TaskWebhookRow>,
) -> ScheduledTaskView {
    ScheduledTaskView {
        id: row.id,
        name: row.name,
        prompt: row.prompt,
        model: row.model,
        project_id: row.project_id,
        session_id: row.session_id,
        agent_id: row.agent_id,
        interval_minutes: row.interval_minutes,
        schedule_kind: row.schedule_kind,
        source_kind: row.source_kind,
        timezone: row.timezone,
        run_time: row.run_time.map(|time| time.format("%H:%M").to_string()),
        weekdays: row
            .weekdays
            .into_iter()
            .filter_map(|day| u8::try_from(day).ok())
            .collect(),
        day_of_month: row.day_of_month.and_then(|day| u8::try_from(day).ok()),
        run_at: row.run_at,
        enabled: row.enabled,
        last_run_at: row.last_run_at,
        next_run_at: row.next_run_at,
        last_run_id: row.last_run_id,
        webhook_configured: webhook.is_some(),
        webhook_last_triggered_at: webhook.and_then(|row| row.last_triggered_at),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn artifact_view(row: lanting_store::ArtifactRow) -> ArtifactView {
    ArtifactView {
        id: row.id,
        session_id: row.session_id,
        run_id: row.run_id,
        message_id: row.message_id,
        title: row.title,
        kind: row.kind,
        language: row.language,
        content: row.content,
        version: row.version,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn site_view(row: lanting_store::SiteRow) -> SiteView {
    SiteView {
        id: row.id,
        artifact_id: row.artifact_id,
        path: format!("/sites/{}", row.slug),
        slug: row.slug,
        title: row.title,
        description: row.description,
        kind: row.kind,
        language: row.language,
        artifact_version: row.artifact_version,
        published_at: row.published_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn public_site_view(row: lanting_store::SiteRow) -> PublicSiteView {
    PublicSiteView {
        id: row.id,
        slug: row.slug,
        title: row.title,
        description: row.description,
        kind: row.kind,
        language: row.language,
        artifact_version: row.artifact_version,
        content: row.content,
        published_at: row.published_at,
        updated_at: row.updated_at,
    }
}

fn artifact_comment_view(row: ArtifactCommentRow, author_name: String) -> ArtifactCommentView {
    ArtifactCommentView {
        id: row.id,
        artifact_id: row.artifact_id,
        user_id: row.user_id,
        author_name,
        body: row.body,
        resolved: row.resolved_at.is_some(),
        resolved_by_user_id: row.resolved_by_user_id,
        resolved_at: row.resolved_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn artifact_version_view(row: lanting_store::ArtifactVersionRow) -> ArtifactVersionView {
    ArtifactVersionView {
        version: row.version,
        title: row.title,
        language: row.language,
        content: row.content,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
    }
}

fn artifact_share_view(row: lanting_store::ArtifactShareRow) -> ArtifactShareView {
    ArtifactShareView {
        id: row.id,
        artifact_id: row.artifact_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn message_view(row: lanting_store::MessageRow) -> Message {
    Message {
        id: row.id,
        session_id: row.session_id,
        role: row.role,
        parts: row.parts,
        run_id: row.run_id,
        created_at: row.created_at,
    }
}

fn session_turn_view(row: lanting_store::messages::TurnRow) -> SessionTurnView {
    let mut preview = String::new();
    for part in &row.parts {
        let text = match part {
            lanting_types::Part::Text { text } => text.as_str(),
            lanting_types::Part::Attachment { name, .. }
            | lanting_types::Part::File { name, .. } => name.as_str(),
            _ => continue,
        };
        if !preview.is_empty() {
            preview.push(' ');
        }
        preview.push_str(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        if preview.chars().count() >= 80 {
            break;
        }
    }
    let preview = if preview.is_empty() {
        "附件消息".to_owned()
    } else if preview.chars().count() > 80 {
        format!("{}…", preview.chars().take(79).collect::<String>())
    } else {
        preview
    };
    SessionTurnView {
        number: row.number,
        message_id: row.message_id,
        preview,
        created_at: row.created_at,
    }
}

async fn notify_group_message(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    space_id: SpaceId,
    actor_user_id: UserId,
    session_title: &str,
) -> Result<(), StoreError> {
    let participants = sessions::list_participants(tx, session_id).await?;
    let actor_name = participants
        .iter()
        .find(|participant| participant.user_id == actor_user_id)
        .map(|participant| participant.display_name.as_str())
        .ok_or_else(|| {
            StoreError::Conflict("user is not a participant in this group chat".to_owned())
        })?;
    let title = if session_title.trim().is_empty() {
        "群聊"
    } else {
        session_title.trim()
    };
    let body = format!("{actor_name} 在“{title}”中发送了新消息");
    let link = format!("session:{session_id}");
    for participant in participants {
        if participant.user_id == actor_user_id {
            continue;
        }
        notifications::create(
            tx,
            notifications::NewNotification {
                space_id,
                user_id: participant.user_id,
                kind: "group_message",
                title: "群聊新消息",
                body: &body,
                link: Some(&link),
            },
        )
        .await?;
    }
    Ok(())
}

fn project_view(row: lanting_store::ProjectRow) -> ProjectView {
    ProjectView {
        id: row.id,
        name: row.name,
        instructions: row.instructions,
        default_model: row.default_model,
        repository_url: row.repository_url,
        visibility: row.visibility,
        created_by_user_id: row.created_by_user_id,
        role: "owner".to_owned(),
        created_at: row.created_at,
    }
}

fn project_view_with_role(row: lanting_store::ProjectRow, role: String) -> ProjectView {
    ProjectView {
        role,
        ..project_view(row)
    }
}

async fn project_view_for_actor(
    tx: &mut TenantTx<'_>,
    row: lanting_store::ProjectRow,
) -> Result<ProjectView, StoreError> {
    let role = match current_actor() {
        Some(actor) if actor.tenant_id == row.tenant_id => {
            projects::access_role(tx, &row, actor.user_id, actor.role).await?
        }
        _ => "owner".to_owned(),
    };
    Ok(project_view_with_role(row, role))
}

fn project_member_view(row: lanting_store::ProjectMemberRow) -> ProjectMemberView {
    ProjectMemberView {
        user_id: row.user_id,
        email: row.email,
        display_name: row.display_name,
        role: row.role,
        created_at: row.created_at,
    }
}

fn project_share_view(row: lanting_store::ProjectShareRow) -> ProjectShareView {
    ProjectShareView {
        id: row.id,
        project_id: row.project_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn credential_view(row: lanting_store::CredentialRow) -> CredentialView {
    CredentialView {
        id: row.id,
        provider: row.provider,
        base_url: row.base_url,
        label: row.label,
        created_at: row.created_at,
    }
}

fn model_config_view(row: lanting_store::ModelConfigRow) -> ModelConfigView {
    let models = serde_json::from_value::<Vec<ModelConfigModel>>(row.models).unwrap_or_default();
    ModelConfigView {
        id: row.id,
        scope: row.scope,
        name: row.name,
        provider: row.provider,
        base_url: row.base_url,
        models,
        created_at: row.created_at,
        updated_at: row.updated_at,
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

async fn plan_view(
    tx: &mut TenantTx<'_>,
    row: lanting_store::PlanRow,
) -> Result<PlanView, StoreError> {
    let steps = plans::steps(tx, row.id).await?;
    Ok(PlanView {
        id: row.id,
        session_id: row.session_id,
        source_run_id: row.source_run_id,
        title: row.title,
        objective: row.objective,
        assumptions: serde_json::from_value(row.assumptions).unwrap_or_default(),
        status: row.status,
        version: row.version,
        confirmed_at: row.confirmed_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
        steps: steps
            .into_iter()
            .map(|step| PlanStepView {
                id: step.id,
                position: step.position,
                title: step.title,
                detail: step.detail,
                completion_criteria: step.completion_criteria,
                checkpoint: step.checkpoint,
            })
            .collect(),
    })
}

async fn goal_view(
    tx: &mut TenantTx<'_>,
    row: lanting_store::GoalRow,
) -> Result<GoalView, StoreError> {
    let steps = goals::steps(tx, row.id).await?;
    let events = goals::events(tx, row.id).await?;
    let active_run_id = goals::active_run_id(tx, row.id).await?;
    Ok(GoalView {
        id: row.id,
        session_id: row.session_id,
        source_plan_id: row.source_plan_id,
        title: row.title,
        objective: row.objective,
        completion_criteria: row.completion_criteria,
        status: row.status,
        pause_reason: row.pause_reason,
        acting_user_id: row.acting_user_id,
        active_run_id,
        started_at: row.started_at,
        finished_at: row.finished_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
        steps: steps
            .into_iter()
            .map(|step| GoalStepView {
                id: step.id,
                position: step.position,
                title: step.title,
                detail: step.detail,
                completion_criteria: step.completion_criteria,
                checkpoint: step.checkpoint,
                status: step.status,
                evidence: step.evidence,
                started_at: step.started_at,
                completed_at: step.completed_at,
            })
            .collect(),
        events: events
            .into_iter()
            .map(|event| GoalEventView {
                id: event.id,
                actor_user_id: event.actor_user_id,
                kind: event.kind,
                payload: event.payload,
                created_at: event.created_at,
            })
            .collect(),
    })
}

fn plan_input(input: PlanInputView) -> plans::PlanInput {
    plans::PlanInput {
        title: input.title,
        objective: input.objective,
        assumptions: input.assumptions,
        steps: input
            .steps
            .into_iter()
            .map(|step| plans::PlanStepInput {
                title: step.title,
                detail: step.detail,
                completion_criteria: step.completion_criteria,
                checkpoint: step.checkpoint,
            })
            .collect(),
    }
}

fn goal_input(input: GoalInputView) -> goals::GoalInput {
    goals::GoalInput {
        title: input.title,
        objective: input.objective,
        completion_criteria: input.completion_criteria,
        steps: input
            .steps
            .into_iter()
            .map(|step| goals::GoalStepInput {
                title: step.title,
                detail: step.detail,
                completion_criteria: step.completion_criteria,
                checkpoint: step.checkpoint,
            })
            .collect(),
    }
}

fn run_status_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Streaming => "streaming",
        RunStatus::ToolCall => "tool_call",
        RunStatus::WaitingApproval => "waiting_approval",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Cancelled => "cancelled",
    }
}

fn run_is_active(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Queued | RunStatus::Streaming | RunStatus::ToolCall | RunStatus::WaitingApproval
    )
}

fn computer_view(row: ComputerRow) -> ComputerView {
    ComputerView {
        id: row.id,
        name: row.name,
        state: row.state,
        image: row.image,
        cpu_limit: row.cpu_limit,
        memory_mb: row.memory_mb,
        expires_at: row.expires_at,
        created_at: row.created_at,
    }
}

fn environment_profile_view(row: lanting_store::EnvironmentProfileRow) -> EnvironmentProfileView {
    EnvironmentProfileView {
        id: row.id,
        space_id: row.space_id,
        name: row.name,
        description: row.description,
        image: row.image,
        cpu_limit: row.cpu_limit,
        memory_mb: row.memory_mb,
        install_script: row.install_script,
        start_script: row.start_script,
        env_vars: row.env_vars,
        required_secrets: row.required_secrets,
        network_secrets: row.network_secrets,
        vpn_secret: row.vpn_secret,
        allowed_hosts: row.allowed_hosts,
        published: row.published,
        visibility: row.visibility,
        created_by_user_id: row.created_by_user_id,
        can_edit: false,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn environment_secret_view(row: lanting_store::EnvironmentSecretRow) -> EnvironmentSecretView {
    EnvironmentSecretView {
        id: row.id,
        name: row.name,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn approval_view(row: lanting_store::ApprovalRow) -> ApprovalView {
    ApprovalView {
        id: row.id,
        run_id: row.run_id,
        tool_call_id: row.tool_call_id,
        tool_name: row.tool_name,
        args: row.args,
        status: row.status,
        created_at: row.created_at,
        decided_at: row.decided_at,
    }
}

fn collection_view(row: lanting_store::CollectionRow) -> CollectionView {
    CollectionView {
        id: row.id,
        project_id: row.project_id,
        name: row.name,
        created_at: row.created_at,
    }
}

fn document_view(row: lanting_store::DocumentRow) -> DocumentView {
    DocumentView {
        id: row.id,
        collection_id: row.collection_id,
        name: row.name,
        mime: row.mime,
        byte_size: row.byte_size,
        object_key: row.object_key,
        status: row.status,
        error: row.error,
        created_at: row.created_at,
    }
}

fn user_file_view(row: UserFileRow) -> UserFileView {
    UserFileView {
        id: row.id,
        name: row.name,
        mime: row.mime,
        kind: row.kind,
        byte_size: row.byte_size,
        created_at: row.created_at,
        object_key: row.object_key,
    }
}

fn search_hit_view(hit: lanting_knowledge::SearchHit) -> SearchHitView {
    SearchHitView {
        chunk_id: hit.chunk_id,
        document_id: hit.document_id,
        document_name: hit.document_name,
        content: hit.content,
        page: hit.page,
        char_offset: hit.char_offset,
        score: hit.score,
    }
}

fn text_matches(haystack: &str, needle_lower: &str) -> bool {
    haystack.to_lowercase().contains(needle_lower)
}

fn citation_view(row: CitationRow) -> CitationView {
    CitationView {
        chunk_id: row.chunk_id,
        document_id: row.document_id,
        document_name: row.document_name,
        content: row.content,
        page: row.page,
        char_offset: row.char_offset,
    }
}

fn memory_view(row: lanting_store::MemoryRow) -> MemoryView {
    MemoryView {
        id: row.id,
        scope: row.scope,
        content: row.content,
        pinned: row.pinned,
        project_id: row.project_id,
        user_id: row.user_id,
        source_session_id: row.source_session_id,
        source_message_id: row.source_message_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn agent_view(row: lanting_store::AgentRow) -> AgentView {
    agent_view_with_oauth(row, &HashMap::new())
}

fn agent_view_with_oauth(
    row: lanting_store::AgentRow,
    credentials: &HashMap<(AgentId, String), serde_json::Value>,
) -> AgentView {
    let agent_id = row.id;
    AgentView {
        id: row.id,
        name: row.name,
        role: row.role,
        description: row.description,
        system_prompt: row.system_prompt,
        model: row.model,
        tools: row.tools,
        skills: row.skills,
        mcp_server_ids: row
            .mcp_server_ids
            .into_iter()
            .map(McpServerId::new)
            .collect(),
        budget: row.budget,
        conversation_starters: row.conversation_starters,
        knowledge_collection_ids: row
            .knowledge_collection_ids
            .into_iter()
            .map(CollectionId::new)
            .collect(),
        actions: agent_action_views(&row.actions, agent_id, credentials),
        version: row.version,
        enabled: row.enabled,
        visibility: row.visibility,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn agent_version_view(row: lanting_store::AgentVersionRow) -> AgentVersionView {
    let agent_id = row.agent_id;
    AgentVersionView {
        agent_id: row.agent_id,
        version: row.version,
        name: row.name,
        role: row.role,
        description: row.description,
        system_prompt: row.system_prompt,
        model: row.model,
        tools: row.tools,
        skills: row.skills,
        mcp_server_ids: row
            .mcp_server_ids
            .into_iter()
            .map(McpServerId::new)
            .collect(),
        budget: row.budget,
        conversation_starters: row.conversation_starters,
        knowledge_collection_ids: row
            .knowledge_collection_ids
            .into_iter()
            .map(CollectionId::new)
            .collect(),
        actions: agent_action_views(&row.actions, agent_id, &HashMap::new()),
        visibility: row.visibility,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
    }
}

fn agent_action_views(
    value: &serde_json::Value,
    agent_id: AgentId,
    credentials: &HashMap<(AgentId, String), serde_json::Value>,
) -> Vec<AgentActionView> {
    StoredAgentAction::parse_list(value)
        .into_iter()
        .map(|action| {
            let has_auth_secret = action.has_secret();
            let has_oauth_client_secret = action.has_oauth_client_secret();
            let oauth_connected = action.auth_type == AgentActionAuthType::OAuth
                && credentials
                    .get(&(agent_id, action.name.clone()))
                    .is_some_and(|value| StoredOAuth::from_value(value).connected());
            AgentActionView {
                name: action.name,
                description: action.description,
                method: action.method,
                url: action.url,
                parameters: action.parameters,
                request_body: action.request_body,
                request_body_required: action.request_body_required,
                auth_type: action.auth_type,
                auth_name: action.auth_name,
                auth_location: action.auth_location,
                has_auth_secret,
                oauth_authorization_url: action.oauth_authorization_url,
                oauth_token_url: action.oauth_token_url,
                oauth_client_id: action.oauth_client_id,
                has_oauth_client_secret,
                oauth_scopes: action.oauth_scopes,
                oauth_token_exchange_method: action.oauth_token_exchange_method,
                oauth_connected,
            }
        })
        .collect()
}

fn agent_action_names(value: &serde_json::Value) -> Vec<String> {
    StoredAgentAction::parse_list(value)
        .into_iter()
        .map(|action| action.name)
        .collect()
}

fn seal_agent_actions(
    cipher: Option<&Cipher>,
    inputs: Vec<AgentActionInput>,
    existing_value: &serde_json::Value,
) -> Result<serde_json::Value, StoreError> {
    let existing = StoredAgentAction::parse_list(existing_value);
    let mut stored = Vec::with_capacity(inputs.len());
    for input in inputs {
        let previous = existing.iter().find(|action| action.name == input.name);
        let mut secret_ciphertext = None;
        let mut secret_nonce = None;
        let uses_static_secret = matches!(
            input.auth_type,
            AgentActionAuthType::Bearer | AgentActionAuthType::ApiKey
        );
        if uses_static_secret && !input.clear_auth_secret {
            if let Some(secret) = input
                .auth_secret
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let cipher = cipher.ok_or_else(|| {
                    StoreError::Conflict(
                        "LANTING_MASTER_KEY is required to store Agent Action credentials"
                            .to_owned(),
                    )
                })?;
                let (ciphertext, nonce) = cipher
                    .encrypt(secret.as_bytes())
                    .map_err(|err| StoreError::Conflict(err.to_string()))?;
                secret_ciphertext = Some(URL_SAFE_NO_PAD.encode(ciphertext));
                secret_nonce = Some(URL_SAFE_NO_PAD.encode(nonce));
            } else if let Some(previous) = previous
                && previous.has_secret()
            {
                secret_ciphertext.clone_from(&previous.secret_ciphertext);
                secret_nonce.clone_from(&previous.secret_nonce);
            }
        }
        let mut oauth_client_secret_ciphertext = None;
        let mut oauth_client_secret_nonce = None;
        if input.auth_type == AgentActionAuthType::OAuth && !input.clear_oauth_client_secret {
            if let Some(secret) = input
                .oauth_client_secret
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let cipher = cipher.ok_or_else(|| {
                    StoreError::Conflict(
                        "LANTING_MASTER_KEY is required to store Agent Action OAuth client secrets"
                            .to_owned(),
                    )
                })?;
                let (ciphertext, nonce) = cipher
                    .encrypt(secret.as_bytes())
                    .map_err(|err| StoreError::Conflict(err.to_string()))?;
                oauth_client_secret_ciphertext = Some(URL_SAFE_NO_PAD.encode(ciphertext));
                oauth_client_secret_nonce = Some(URL_SAFE_NO_PAD.encode(nonce));
            } else if let Some(previous) = previous
                && previous.auth_type == AgentActionAuthType::OAuth
                && previous.has_oauth_client_secret()
                && previous.oauth_client_id == input.oauth_client_id
            {
                oauth_client_secret_ciphertext.clone_from(&previous.oauth_client_secret_ciphertext);
                oauth_client_secret_nonce.clone_from(&previous.oauth_client_secret_nonce);
            }
        }
        let (auth_name, auth_location) = match input.auth_type {
            AgentActionAuthType::ApiKey => (
                input
                    .auth_name
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty()),
                Some(
                    input
                        .auth_location
                        .unwrap_or_else(|| "header".to_owned())
                        .trim()
                        .to_ascii_lowercase(),
                ),
            ),
            AgentActionAuthType::None
            | AgentActionAuthType::Bearer
            | AgentActionAuthType::OAuth => (None, None),
        };
        let is_oauth = input.auth_type == AgentActionAuthType::OAuth;
        stored.push(StoredAgentAction {
            name: input.name.trim().to_owned(),
            description: input.description.trim().to_owned(),
            method: input.method.trim().to_ascii_uppercase(),
            url: input.url.trim().to_owned(),
            parameters: input.parameters,
            request_body: input.request_body,
            request_body_required: input.request_body_required,
            auth_type: input.auth_type,
            auth_name,
            auth_location,
            secret_ciphertext,
            secret_nonce,
            oauth_authorization_url: is_oauth
                .then_some(input.oauth_authorization_url)
                .flatten()
                .map(|value| value.trim().to_owned()),
            oauth_token_url: is_oauth
                .then_some(input.oauth_token_url)
                .flatten()
                .map(|value| value.trim().to_owned()),
            oauth_client_id: is_oauth
                .then_some(input.oauth_client_id)
                .flatten()
                .map(|value| value.trim().to_owned()),
            oauth_client_secret_ciphertext,
            oauth_client_secret_nonce,
            oauth_scopes: if is_oauth {
                input.oauth_scopes
            } else {
                Vec::new()
            },
            oauth_token_exchange_method: is_oauth
                .then_some(input.oauth_token_exchange_method)
                .flatten()
                .map(|value| value.trim().to_ascii_lowercase()),
        });
    }
    Ok(StoredAgentAction::list_to_value(&stored))
}

fn agent_share_view(row: lanting_store::AgentShareRow) -> AgentShareView {
    AgentShareView {
        id: row.id,
        agent_id: row.agent_id,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn agent_store_listing_view(
    row: AgentListingRow,
    installed: bool,
    favorited: bool,
    installed_version: Option<i32>,
) -> AgentStoreListingView {
    let update_available = installed_version.is_some_and(|version| row.version > version);
    AgentStoreListingView {
        id: row.id,
        name: row.name,
        role: row.role,
        description: row.description,
        creator_name: row.creator_name,
        creator_website: row.creator_website,
        creator_domain: row.creator_domain,
        creator_domain_verified: row.creator_domain_verified,
        category: row.category,
        tags: row.tags,
        model: row.model,
        tools: row.tools,
        skills: row.skills,
        mcp_servers: row.mcp_servers,
        conversation_starters: row.conversation_starters,
        actions: row.action_names,
        version: row.version,
        install_count: row.install_count,
        run_count: row.run_count,
        published: row.published,
        installed,
        installed_version,
        update_available,
        favorited,
        published_at: row.published_at,
        updated_at: row.updated_at,
    }
}

fn builder_profile_view(
    row: Option<lanting_store::BuilderProfileRow>,
    fallback_name: &str,
) -> BuilderProfileView {
    let Some(row) = row else {
        return BuilderProfileView {
            display_name: fallback_name.to_owned(),
            website_url: None,
            domain: None,
            domain_verified: false,
            verification_token: None,
            verification_record: None,
            verification_value: None,
            verified_at: None,
            updated_at: None,
        };
    };
    let verified = row.verified_at.is_some();
    let record = row.domain.as_deref().map(verification_record);
    let value = row
        .verification_token
        .as_deref()
        .map(|token| format!("lanting-verification={token}"));
    BuilderProfileView {
        display_name: row.display_name,
        website_url: row.website_url,
        domain: row.domain,
        domain_verified: verified,
        verification_token: row.verification_token,
        verification_record: record,
        verification_value: value,
        verified_at: row.verified_at,
        updated_at: Some(row.updated_at),
    }
}

fn public_profile_site_view(row: lanting_store::PublicProfileSiteRow) -> PublicProfileSiteView {
    PublicProfileSiteView {
        path: format!("/sites/{}", row.slug),
        id: row.site_id,
        slug: row.slug,
        title: row.title,
        description: row.description,
        kind: row.kind,
        language: row.language,
        updated_at: row.updated_at,
    }
}

fn public_profile_view(
    display_name: String,
    row: lanting_store::PublicProfileRow,
    sites: Vec<lanting_store::PublicProfileSiteRow>,
) -> PublicProfileView {
    PublicProfileView {
        display_name,
        slug: row.slug,
        bio: row.bio,
        sites: sites.into_iter().map(public_profile_site_view).collect(),
        updated_at: row.updated_at,
    }
}

fn my_public_profile_view(
    display_name: &str,
    row: Option<lanting_store::PublicProfileRow>,
    selected_sites: Vec<lanting_store::PublicProfileSiteRow>,
    available_sites: Vec<lanting_store::PublicProfileSiteRow>,
) -> MyPublicProfileView {
    let (slug, bio, is_public, path, updated_at) = match row {
        Some(row) => {
            let slug = row.slug;
            (
                Some(slug.clone()),
                row.bio,
                row.is_public,
                Some(format!("/profiles/{slug}")),
                Some(row.updated_at),
            )
        }
        None => (None, String::new(), false, None, None),
    };
    MyPublicProfileView {
        display_name: display_name.to_owned(),
        slug,
        bio,
        is_public,
        path,
        sites: selected_sites
            .into_iter()
            .map(public_profile_site_view)
            .collect(),
        available_sites: available_sites
            .into_iter()
            .map(public_profile_site_view)
            .collect(),
        updated_at,
    }
}

async fn load_my_public_profile(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
) -> Result<MyPublicProfileView, StoreError> {
    let user = users::get(tx, user_id).await?;
    let profile = public_profiles::get(tx, user_id).await?;
    let selected = public_profiles::list_selected_sites(tx, user_id).await?;
    let available = public_profiles::list_owned_sites(tx, user_id).await?;
    Ok(my_public_profile_view(
        &user.display_name,
        profile,
        selected,
        available,
    ))
}

fn mcp_oauth_connection_view(
    row: &lanting_store::McpUserOAuthAccountRow,
) -> McpOAuthConnectionView {
    let oauth = StoredOAuth::from_value(&row.oauth);
    McpOAuthConnectionView {
        id: row.id,
        label: row.label.clone(),
        account_hint: row.account_hint.clone(),
        is_default: row.is_default,
        expires_at: oauth
            .expires_at
            .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0)),
        scope: oauth.scope,
        connected_at: oauth
            .connected_at
            .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0)),
    }
}

fn agent_hook_view(row: lanting_store::AgentHookRow) -> AgentHookView {
    AgentHookView {
        id: row.id,
        name: row.name,
        event: row.event,
        matcher: row.matcher,
        handler_type: row.handler_type,
        server_name: row.server_name,
        tool_name: row.tool_name,
        command: row.command,
        input_template: row.input_template,
        timeout_secs: row.timeout_secs,
        enabled: row.enabled,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn service_account_view(row: lanting_store::ServiceAccountRow) -> ServiceAccountView {
    ServiceAccountView {
        id: row.id,
        name: row.name,
        role: row.role,
        enabled: row.enabled,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn service_account_token_view(
    row: lanting_store::ServiceAccountTokenRow,
) -> ServiceAccountTokenView {
    ServiceAccountTokenView {
        id: row.id,
        service_account_id: row.service_account_id,
        name: row.name,
        scopes: row.scopes,
        expires_at: row.expires_at,
        created_by_user_id: row.created_by_user_id,
        created_at: row.created_at,
        revoked_at: row.revoked_at,
        token: None,
    }
}

#[derive(Default)]
pub(crate) struct ImportExisting {
    pub(crate) custom_instructions: String,
    pub(crate) projects: HashMap<String, ProjectId>,
    pub(crate) sessions: HashSet<String>,
    pub(crate) memories: HashSet<String>,
    pub(crate) prompts: HashSet<String>,
    pub(crate) skills: HashSet<String>,
    pub(crate) mcp_servers: HashSet<String>,
    pub(crate) hooks: HashSet<String>,
    pub(crate) agents: HashSet<String>,
}

async fn load_import_existing(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
) -> Result<ImportExisting, StoreError> {
    let user = users::get(tx, user_id).await?;
    let custom_instructions = user
        .preferences
        .get("custom_instructions")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let projects = projects::list(tx, Some(space_id), projects::MAX_LIST_LIMIT)
        .await?
        .into_iter()
        .map(|project| (project.name.to_ascii_lowercase(), project.id))
        .collect();
    let sessions = sessions::list(
        tx,
        sessions::SessionFilter {
            space_id: Some(space_id),
            project_id: None,
            archived: None,
            limit: sessions::MAX_LIST_LIMIT,
            offset: 0,
        },
    )
    .await?
    .into_iter()
    .map(|session| session.title.trim().to_ascii_lowercase())
    .collect();
    let memories = memories::list_for_user(tx, space_id, user_id)
        .await?
        .into_iter()
        .map(|memory| memory.content.trim().to_owned())
        .collect();
    let prompts = prompts::list(tx, space_id, user_id)
        .await?
        .into_iter()
        .map(|prompt| prompt.title.trim().to_ascii_lowercase())
        .collect();
    let skills = integrations::list_skills(tx, space_id)
        .await?
        .into_iter()
        .map(|skill| skill.name.trim().to_ascii_lowercase())
        .collect();
    let mcp_servers = integrations::list_mcp_servers(tx, space_id)
        .await?
        .into_iter()
        .map(|server| server.name.trim().to_ascii_lowercase())
        .collect();
    let hooks = hooks::list(tx, space_id)
        .await?
        .into_iter()
        .map(|hook| hook.name.trim().to_ascii_lowercase())
        .collect();
    let agents = agents::list(tx, space_id)
        .await?
        .into_iter()
        .map(|agent| agent.name.trim().to_ascii_lowercase())
        .collect();
    Ok(ImportExisting {
        custom_instructions,
        projects,
        sessions,
        memories,
        prompts,
        skills,
        mcp_servers,
        hooks,
        agents,
    })
}

fn import_counts(bundle: &WorkspaceImportBundle) -> ImportCounts {
    ImportCounts {
        custom_instructions: usize::from(!bundle.custom_instructions.trim().is_empty()),
        projects: bundle.projects.len(),
        chats: bundle.chats.len(),
        messages: bundle.chats.iter().map(|chat| chat.messages.len()).sum(),
        memories: bundle.memories.len(),
        prompts: bundle.prompts.len(),
        skills: bundle.skills.len(),
        mcp_servers: bundle.mcp_servers.len(),
        hooks: bundle.hooks.len(),
        agents: bundle.agents.len(),
    }
}

pub(crate) fn import_preview_from_existing(
    input: &WorkspaceImportInput,
    existing: &ImportExisting,
) -> WorkspaceImportPreview {
    let bundle = &input.payload;
    let counts = import_counts(bundle);
    let mut conflicts = Vec::new();
    let mut warnings = Vec::new();
    let mut needs_setup = Vec::new();
    if !bundle.custom_instructions.trim().is_empty()
        && existing
            .custom_instructions
            .contains(bundle.custom_instructions.trim())
    {
        conflicts.push("custom_instructions already imported".to_owned());
    }
    let mut imported_projects = existing.projects.clone();
    for project in &bundle.projects {
        let key = project.name.trim().to_ascii_lowercase();
        if existing.projects.contains_key(&key) {
            conflicts.push(format!("project already exists: {}", project.name.trim()));
        } else {
            imported_projects
                .entry(key)
                .or_insert_with(|| ProjectId::new(Uuid::nil()));
        }
    }
    for chat in &bundle.chats {
        let key = chat.title.trim().to_ascii_lowercase();
        if existing.sessions.contains(&key) {
            conflicts.push(format!("chat already exists: {}", chat.title.trim()));
        }
        if let Some(project) = chat.project.as_deref()
            && !imported_projects.contains_key(&project.trim().to_ascii_lowercase())
        {
            warnings.push(format!(
                "chat {} references unknown project {}; it will be imported without a project",
                chat.title.trim(),
                project.trim()
            ));
        }
    }
    for memory in &bundle.memories {
        if existing.memories.contains(memory.content.trim()) {
            conflicts.push(format!("memory already exists: {}", memory.content.trim()));
        }
    }
    for prompt in &bundle.prompts {
        if existing
            .prompts
            .contains(&prompt.title.trim().to_ascii_lowercase())
        {
            conflicts.push(format!("prompt already exists: {}", prompt.title.trim()));
        }
    }
    for skill in &bundle.skills {
        if existing
            .skills
            .contains(&skill.name.trim().to_ascii_lowercase())
        {
            conflicts.push(format!("skill already exists: {}", skill.name.trim()));
        }
    }
    let mut known_mcp = existing.mcp_servers.clone();
    for server in &bundle.mcp_servers {
        let key = server.name.trim().to_ascii_lowercase();
        if existing.mcp_servers.contains(&key) {
            conflicts.push(format!("MCP server already exists: {}", server.name.trim()));
        } else {
            known_mcp.insert(key);
        }
    }
    if !bundle.mcp_servers.is_empty() {
        needs_setup.push(
            "MCP servers were imported without credentials; finish authentication separately"
                .to_owned(),
        );
    }
    for hook in &bundle.hooks {
        if existing
            .hooks
            .contains(&hook.name.trim().to_ascii_lowercase())
        {
            conflicts.push(format!("hook already exists: {}", hook.name.trim()));
        }
        if (hook.handler_type.trim().is_empty() || hook.handler_type == "mcp_tool")
            && let Some(server) = hook.server_name.as_deref()
            && !known_mcp.contains(&server.trim().to_ascii_lowercase())
        {
            needs_setup.push(format!(
                "hook {} references unknown MCP server {}",
                hook.name.trim(),
                server.trim()
            ));
        }
    }
    for agent in &bundle.agents {
        if existing
            .agents
            .contains(&agent.name.trim().to_ascii_lowercase())
        {
            conflicts.push(format!("agent already exists: {}", agent.name.trim()));
        }
    }
    WorkspaceImportPreview {
        source: input.source.clone(),
        counts,
        conflicts,
        warnings,
        needs_setup,
    }
}

pub(crate) fn mcp_server_view(
    row: McpServerRow,
    user_accounts: &[lanting_store::McpUserOAuthAccountRow],
) -> McpServerView {
    let mut oauth = StoredOAuth::from_value(&row.oauth);
    oauth.clear_tokens();
    if let Some(default) = user_accounts.iter().find(|account| account.is_default) {
        oauth.copy_tokens_from(&StoredOAuth::from_value(&default.oauth));
    }
    let connections = user_accounts
        .iter()
        .map(mcp_oauth_connection_view)
        .collect::<Vec<_>>();
    McpServerView {
        id: row.id,
        name: row.name,
        transport: row.transport,
        endpoint: row.endpoint,
        command: row.command,
        args: row.args,
        has_bearer: row.has_bearer,
        oauth_enabled: oauth.enabled,
        oauth_connected: !connections.is_empty(),
        oauth_default_connection_id: connections
            .iter()
            .find(|connection| connection.is_default)
            .map(|connection| connection.id),
        oauth_connections: connections,
        oauth_expires_at: oauth
            .expires_at
            .and_then(|timestamp| DateTime::from_timestamp(timestamp, 0)),
        oauth_scope: oauth.scope,
        allowed_tools: row.allowed_tools,
        approval_policy: row.approval_policy,
        enabled: row.enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn parse_mcp_app_tool_name(name: &str) -> Result<(&str, &str), McpAppCallError> {
    let rest = name
        .strip_prefix("mcp:")
        .ok_or_else(|| McpAppCallError::InvalidName(name.to_owned()))?;
    let (server, tool) = rest
        .split_once(':')
        .ok_or_else(|| McpAppCallError::InvalidName(name.to_owned()))?;
    if server.trim().is_empty() || tool.trim().is_empty() {
        return Err(McpAppCallError::InvalidName(name.to_owned()));
    }
    Ok((server, tool))
}

fn stored_oauth_metadata(
    stored: &StoredOAuth,
) -> Result<AuthorizationServerMetadata, McpOAuthError> {
    let authorization_endpoint = stored.authorization_endpoint.clone().ok_or_else(|| {
        McpOAuthError::Config("OAuth authorization endpoint is missing".to_owned())
    })?;
    let token_endpoint = stored
        .token_endpoint
        .clone()
        .ok_or_else(|| McpOAuthError::Config("OAuth token endpoint is missing".to_owned()))?;
    Ok(AuthorizationServerMetadata {
        issuer: None,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint: stored.registration_endpoint.clone(),
        scopes_supported: stored.scopes.clone(),
        code_challenge_methods_supported: vec!["S256".to_owned()],
    })
}

fn agent_action_oauth_metadata(
    action: &StoredAgentAction,
) -> Result<AuthorizationServerMetadata, AgentActionOAuthError> {
    let authorization_endpoint = action.oauth_authorization_url.clone().ok_or_else(|| {
        AgentActionOAuthError::Config("OAuth authorization URL is missing".to_owned())
    })?;
    let token_endpoint = action
        .oauth_token_url
        .clone()
        .ok_or_else(|| AgentActionOAuthError::Config("OAuth token URL is missing".to_owned()))?;
    Ok(AuthorizationServerMetadata {
        issuer: None,
        authorization_endpoint,
        token_endpoint,
        registration_endpoint: None,
        scopes_supported: action.oauth_scopes.clone(),
        code_challenge_methods_supported: vec!["S256".to_owned()],
    })
}

fn agent_action_oauth_token_method(action: &StoredAgentAction) -> Option<&'static str> {
    match action.oauth_token_exchange_method.as_deref() {
        Some("basic") => Some("client_secret_basic"),
        Some(_) => Some("client_secret_post"),
        None => None,
    }
}

fn decrypt_agent_action_oauth_field(
    cipher: &Cipher,
    ciphertext: &str,
    nonce: &str,
) -> Result<String, AgentActionOAuthError> {
    let ciphertext = URL_SAFE_NO_PAD
        .decode(ciphertext)
        .map_err(|err| AgentActionOAuthError::Config(err.to_string()))?;
    let nonce = URL_SAFE_NO_PAD
        .decode(nonce)
        .map_err(|err| AgentActionOAuthError::Config(err.to_string()))?;
    let plaintext = cipher
        .decrypt(&ciphertext, &nonce)
        .map_err(|err| AgentActionOAuthError::Config(err.to_string()))?;
    String::from_utf8(plaintext).map_err(|err| AgentActionOAuthError::Config(err.to_string()))
}

fn random_oauth_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn encrypt_oauth_field(cipher: &Cipher, value: &[u8]) -> Result<(String, String), McpOAuthError> {
    let (ciphertext, nonce) = cipher
        .encrypt(value)
        .map_err(|err| McpOAuthError::Config(err.to_string()))?;
    Ok((
        URL_SAFE_NO_PAD.encode(ciphertext),
        URL_SAFE_NO_PAD.encode(nonce),
    ))
}

fn decrypt_oauth_field(
    cipher: &Cipher,
    ciphertext: &str,
    nonce: &str,
) -> Result<String, McpOAuthError> {
    let ciphertext = URL_SAFE_NO_PAD
        .decode(ciphertext)
        .map_err(|err| McpOAuthError::Config(err.to_string()))?;
    let nonce = URL_SAFE_NO_PAD
        .decode(nonce)
        .map_err(|err| McpOAuthError::Config(err.to_string()))?;
    let plaintext = cipher
        .decrypt(&ciphertext, &nonce)
        .map_err(|err| McpOAuthError::Config(err.to_string()))?;
    String::from_utf8(plaintext).map_err(|err| McpOAuthError::Config(err.to_string()))
}

fn apply_oauth_token(
    cipher: &Cipher,
    stored: &mut StoredOAuth,
    token: TokenResponse,
) -> Result<(), McpOAuthError> {
    let (ciphertext, nonce) = encrypt_oauth_field(cipher, token.access_token.as_bytes())?;
    stored.access_token_ciphertext = Some(ciphertext);
    stored.access_token_nonce = Some(nonce);
    if let Some(refresh_token) = token.refresh_token {
        let (ciphertext, nonce) = encrypt_oauth_field(cipher, refresh_token.as_bytes())?;
        stored.refresh_token_ciphertext = Some(ciphertext);
        stored.refresh_token_nonce = Some(nonce);
    }
    stored.token_type = token.token_type.or_else(|| Some("Bearer".to_owned()));
    if let Some(scope) = token.scope {
        stored.scope = Some(scope);
    }
    stored.expires_at = token
        .expires_in
        .map(|seconds| Utc::now().timestamp() + seconds.max(0));
    Ok(())
}

pub(crate) fn skill_view(row: SkillRow) -> SkillView {
    SkillView {
        id: row.id,
        name: row.name,
        description: row.description,
        version: row.version,
        body: row.body,
        scripts: row.scripts,
        assets: row.assets,
        source_url: row.source_url,
        enabled: row.enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub(crate) fn workspace_plugin_view(row: WorkspacePluginRow) -> WorkspacePluginView {
    WorkspacePluginView {
        id: row.id,
        plugin_id: row.plugin_id,
        name: row.name,
        version: row.version,
        description: row.description,
        manifest_url: row.manifest_url,
        manifest: row.manifest,
        enabled: row.enabled,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn space_settings_view(row: SpaceSettingsRow) -> SpaceSettingsView {
    SpaceSettingsView {
        allowed_models: row.allowed_models,
        allowed_ip_cidrs: row.allowed_ip_cidrs,
        agent_store_browsing_enabled: row.agent_store_browsing_enabled,
        agent_store_publishing_enabled: row.agent_store_publishing_enabled,
        default_model: row.default_model,
        embedding_model: row.embedding_model,
        speech_model: row.speech_model,
        transcription_model: row.transcription_model,
        workspace_instructions: row.workspace_instructions,
        retention_days: row.retention_days,
        run_quota_per_day: row.run_quota_per_day,
        member_run_quota_per_day: row.member_run_quota_per_day,
        legal_hold: row.legal_hold_enabled,
        legal_hold_reason: row.legal_hold_reason,
        legal_hold_updated_at: row.legal_hold_updated_at,
        updated_at: row.updated_at,
    }
}

fn workspace_domain_view(row: WorkspaceDomainRow) -> WorkspaceDomainView {
    let verified = row.verified_at.is_some();
    WorkspaceDomainView {
        id: row.id,
        domain: row.domain.clone(),
        auto_join_role: row.auto_join_role,
        verified,
        verification_token: row.verification_token.clone(),
        verification_record: (!verified).then(|| verification_record(&row.domain)),
        verification_value: row.verification_token.as_deref().map(verification_value),
        verified_at: row.verified_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn audit_webhook_view(row: Option<AuditWebhookRow>, secret: Option<String>) -> AuditWebhookView {
    let Some(row) = row else {
        return AuditWebhookView {
            configured: false,
            enabled: false,
            endpoint: None,
            secret_configured: false,
            secret,
            updated_at: None,
            last_delivery_at: None,
            last_error: None,
            consecutive_failures: 0,
        };
    };
    AuditWebhookView {
        configured: true,
        enabled: row.enabled,
        endpoint: Some(row.endpoint),
        secret_configured: true,
        secret,
        updated_at: Some(row.updated_at),
        last_delivery_at: row.last_delivery_at,
        last_error: row.last_error,
        consecutive_failures: row.consecutive_failures,
    }
}

pub(crate) fn new_audit_webhook_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("lanting_whsec_{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn encrypt_audit_webhook_secret(
    cipher: Option<&Cipher>,
    secret: &str,
) -> Result<(Vec<u8>, Vec<u8>), StoreError> {
    let cipher = cipher.ok_or_else(|| {
        StoreError::Conflict(
            "LANTING_MASTER_KEY is required to configure audit webhook secrets".to_owned(),
        )
    })?;
    cipher.encrypt(secret.as_bytes()).map_err(|_| {
        StoreError::Conflict("could not encrypt the audit webhook signing secret".to_owned())
    })
}

async fn ensure_deletions_allowed(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
) -> Result<(), StoreError> {
    if integrations::is_legal_hold_enabled(tx, space_id).await? {
        return Err(StoreError::Conflict(
            "legal hold is active; disable it before deleting workspace data".to_owned(),
        ));
    }
    Ok(())
}

async fn ensure_agent_collections(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[CollectionId],
) -> Result<(), StoreError> {
    for id in ids {
        if !collections::exists_in_space(tx, space_id, *id).await? {
            return Err(StoreError::Conflict(format!(
                "agent knowledge collection {id} does not belong to this space"
            )));
        }
    }
    Ok(())
}

async fn ensure_agent_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[McpServerId],
) -> Result<(), StoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    let existing = integrations::list_mcp_servers(tx, space_id)
        .await?
        .into_iter()
        .map(|server| server.id)
        .collect::<std::collections::HashSet<_>>();
    for id in ids {
        if !existing.contains(id) {
            return Err(StoreError::Conflict(format!(
                "agent MCP server {id} does not belong to this space"
            )));
        }
    }
    Ok(())
}

async fn existing_agent_mcp_servers(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[McpServerId],
) -> Result<Vec<McpServerId>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let existing = integrations::list_mcp_servers(tx, space_id)
        .await?
        .into_iter()
        .map(|server| server.id)
        .collect::<std::collections::HashSet<_>>();
    Ok(ids
        .iter()
        .copied()
        .filter(|id| existing.contains(id))
        .collect())
}

async fn existing_agent_collections(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[CollectionId],
) -> Result<Vec<CollectionId>, StoreError> {
    let mut existing = Vec::with_capacity(ids.len());
    for id in ids {
        if collections::exists_in_space(tx, space_id, *id).await? {
            existing.push(*id);
        }
    }
    Ok(existing)
}

fn membership_view(row: MembershipRow) -> MembershipView {
    MembershipView {
        space_id: row.space_id,
        space_name: row.space_name,
        space_description: row.space_description,
        parent_space_id: row.space_parent_space_id,
        inherit_from_parent: row.space_inherit_from_parent,
        role: row.role,
        created_at: row.created_at,
    }
}

pub(crate) fn space_view(row: lanting_store::SpaceRow) -> SpaceView {
    SpaceView {
        id: row.id,
        name: row.name,
        description: row.description,
        parent_space_id: row.parent_space_id,
        inherit_from_parent: row.inherit_from_parent,
        created_at: row.created_at,
    }
}

fn member_view(row: MembershipRow) -> MemberView {
    MemberView {
        user_id: row.user_id,
        email: row.email,
        display_name: row.display_name,
        role: row.role,
        created_at: row.created_at,
    }
}

fn scim_user_view(row: lanting_store::ScimUserRow) -> ScimUserView {
    ScimUserView {
        user_id: row.user_id,
        external_id: row.external_id,
        user_name: row.user_name,
        display_name: row.display_name,
        role: row.role,
        active: row.active,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn invitation_view(row: InvitationRow) -> InvitationView {
    InvitationView {
        id: row.id,
        space_id: row.space_id,
        email: row.email,
        role: row.role,
        expires_at: row.expires_at,
        accepted_at: row.accepted_at,
        revoked_at: row.revoked_at,
        created_at: row.created_at,
    }
}

fn audit_event_view(row: lanting_store::AuditEventRow) -> AuditEventView {
    AuditEventView {
        id: row.id,
        user_id: row.user_id,
        action: row.action,
        resource: row.resource,
        metadata: row.metadata,
        created_at: row.created_at,
    }
}

fn model_is_allowed(allowed: &[String], model: &str) -> bool {
    allowed.is_empty()
        || allowed
            .iter()
            .any(|entry| entry == model || lanting_provider::upstream_model_id(entry) == model)
}

fn select_run_model(
    requested: Option<String>,
    agent_model: Option<String>,
    project_model: Option<String>,
    workspace_model: Option<String>,
    deployment_model: &str,
) -> String {
    requested
        .or(agent_model)
        .or(project_model)
        .or(workspace_model)
        .unwrap_or_else(|| deployment_model.to_owned())
}

fn merge_run_budget(
    base: Option<serde_json::Value>,
    extra: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let mut merged = base
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    merged.remove("knowledge_collection_ids");
    if let Some(extra) = extra.and_then(|value| value.as_object().cloned()) {
        for (key, value) in extra {
            merged.insert(key, value);
        }
    }
    (!merged.is_empty()).then_some(serde_json::Value::Object(merged))
}

fn knowledge_collections_from_budget(
    budget: Option<&serde_json::Value>,
) -> Result<Vec<CollectionId>, StoreError> {
    let Some(value) = budget.and_then(|budget| budget.get("knowledge_collection_ids")) else {
        return Ok(Vec::new());
    };
    let values = value.as_array().ok_or_else(|| {
        StoreError::Conflict("knowledge_collection_ids must be an array".to_owned())
    })?;
    let mut selected = Vec::with_capacity(values.len());
    for value in values {
        let raw = value.as_str().ok_or_else(|| {
            StoreError::Conflict("knowledge collection identifiers must be strings".to_owned())
        })?;
        let id = raw.parse::<CollectionId>().map_err(|_| {
            StoreError::Conflict("invalid knowledge collection identifier".to_owned())
        })?;
        if !selected.contains(&id) {
            selected.push(id);
        }
    }
    Ok(selected)
}

async fn embed_text(
    resolver: &ModelResolver,
    tenant_id: TenantId,
    space_id: SpaceId,
    actor_user_id: Option<UserId>,
    text: &str,
) -> Option<Vec<f32>> {
    let resolved = resolver
        .resolve_role(tenant_id, space_id, actor_user_id, ModelRole::Embedding)
        .await
        .ok()?;
    let mut vectors = resolved
        .provider
        .embed(EmbedRequest {
            model: resolved.reference.model().to_owned(),
            input: vec![text.to_owned()],
        })
        .await
        .ok()?;
    vectors
        .drain(..)
        .next()
        .filter(|vector| vector.len() == lanting_knowledge::SCHEMA_EMBEDDING_DIM)
}

#[async_trait]
impl Backend for PgBackend {
    async fn list_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: SessionFilter,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = sessions::list(
            &mut tx,
            sessions::SessionFilter {
                space_id: Some(space_id),
                project_id: filter.project_id,
                archived: filter.archived,
                limit: filter.limit.clamp(1, sessions::MAX_LIST_LIMIT),
                offset: filter.offset.max(0),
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
        input: CreateSessionInput<'_>,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id,
                project_id: input.project_id,
                title: input.title,
                temporary: input.temporary,
                group_chat: input.group_chat,
                created_by_user_id: Some(input.created_by_user_id),
            },
        )
        .await?;
        if input.group_chat {
            sessions::add_participants(
                &mut tx,
                row.id,
                space_id,
                input.created_by_user_id,
                input.participant_user_ids,
            )
            .await?;
        }
        tx.commit().await?;

        Ok(session_view(row))
    }

    async fn update_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        patch: SessionPatch,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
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

    async fn get_session_draft(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<SessionDraftView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = session_drafts::get(&mut tx, space_id, session_id, user_id).await?;
        tx.commit().await?;
        Ok(SessionDraftView {
            session_id,
            text: row
                .as_ref()
                .map(|draft| draft.text.clone())
                .unwrap_or_default(),
            updated_at: row.map(|draft| draft.updated_at),
        })
    }

    async fn save_session_draft(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        text: &str,
    ) -> Result<SessionDraftView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = session_drafts::save(&mut tx, space_id, session_id, user_id, text).await?;
        tx.commit().await?;
        Ok(SessionDraftView {
            session_id,
            text: row
                .as_ref()
                .map(|draft| draft.text.clone())
                .unwrap_or_default(),
            updated_at: row.map(|draft| draft.updated_at),
        })
    }

    async fn delete_session(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        ensure_deletions_allowed(&mut tx, session.space_id).await?;
        sessions::delete(&mut tx, session_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn bulk_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: SessionBulkInput,
    ) -> Result<SessionBulkResultView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        if input.action == SessionBulkAction::Delete {
            ensure_deletions_allowed(&mut tx, space_id).await?;
        }
        let action = match input.action {
            SessionBulkAction::Archive => sessions::BulkSessionAction::Archive,
            SessionBulkAction::Unarchive => sessions::BulkSessionAction::Unarchive,
            SessionBulkAction::Pin => sessions::BulkSessionAction::Pin,
            SessionBulkAction::Unpin => sessions::BulkSessionAction::Unpin,
            SessionBulkAction::Delete => sessions::BulkSessionAction::Delete,
            SessionBulkAction::Move => sessions::BulkSessionAction::Move,
        };
        let affected = sessions::bulk_mutate(
            &mut tx,
            space_id,
            user_id,
            action,
            input.session_ids.as_deref(),
            input.project_id,
            input.target_project_id,
        )
        .await?;
        tx.commit().await?;
        Ok(SessionBulkResultView {
            action: input.action,
            affected,
        })
    }

    async fn get_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<LockedChatPinView, LockedChatError> {
        let mut tx = self.begin(tenant_id).await?;
        let status = locked_chat::status(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(locked_chat_pin_view(status))
    }

    async fn set_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        current_pin: Option<&str>,
        new_pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError> {
        let mut tx = self.begin(tenant_id).await?;
        if locked_chat::configured(&mut tx, user_id).await? {
            let current_pin = current_pin.ok_or(LockedChatError::CurrentPinRequired)?;
            let result = locked_chat::verify(&mut tx, user_id, current_pin).await?;
            require_valid_locked_chat_pin(result)?;
        }
        let hash = locked_chat::hash_pin(new_pin)?;
        locked_chat::set_pin(&mut tx, user_id, &hash).await?;
        let status = locked_chat::status(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(locked_chat_pin_view(status))
    }

    async fn remove_locked_chat_pin(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatPinView, LockedChatError> {
        let mut tx = self.begin(tenant_id).await?;
        let result = locked_chat::verify(&mut tx, user_id, pin).await?;
        require_valid_locked_chat_pin(result)?;
        locked_chat::remove_pin_and_unlock_sessions(&mut tx, user_id).await?;
        let status = locked_chat::status(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(locked_chat_pin_view(status))
    }

    async fn unlock_locked_chat(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        pin: &str,
    ) -> Result<LockedChatUnlockView, LockedChatError> {
        let mut tx = self.begin(tenant_id).await?;
        let result = locked_chat::verify(&mut tx, user_id, pin).await?;
        require_valid_locked_chat_pin(result)?;
        let (token, token_hash) = Self::new_locked_chat_unlock();
        let expires_at = Utc::now() + Duration::minutes(15);
        locked_chat::create_unlock(&mut tx, tenant_id, user_id, &token_hash, expires_at).await?;
        tx.commit().await?;
        Ok(LockedChatUnlockView { token, expires_at })
    }

    async fn list_locked_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        if !locked_chat::unlock_is_valid(&mut tx, tenant_id, user_id, token_hash).await? {
            tx.commit().await?;
            return Ok(Vec::new());
        }
        let rows = sessions::list_locked(&mut tx, space_id, limit, offset).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(session_view).collect())
    }

    async fn lock_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = sessions::set_family_locked(&mut tx, space_id, user_id, session_id, true).await?;
        tx.commit().await?;
        Ok(session_view(row))
    }

    async fn unlock_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        session_id: SessionId,
    ) -> Result<SessionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row =
            sessions::set_family_locked(&mut tx, space_id, user_id, session_id, false).await?;
        tx.commit().await?;
        Ok(session_view(row))
    }

    async fn list_session_participants(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionParticipantView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = sessions::list_participants(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(participant_view).collect())
    }

    async fn add_session_participants(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_ids: &[UserId],
    ) -> Result<Vec<SessionParticipantView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if let Some(owner_id) = session
            .created_by_user_id
            .or_else(|| user_ids.first().copied())
        {
            sessions::add_participants(&mut tx, session_id, session.space_id, owner_id, user_ids)
                .await?;
        }
        let rows = sessions::list_participants(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(participant_view).collect())
    }

    async fn remove_session_participant(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let removed = sessions::remove_participant(&mut tx, session_id, user_id).await?;
        tx.commit().await?;
        Ok(removed)
    }

    async fn list_message_authors(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<MessageAuthorView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = messages::authors_for_session(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|(message_id, user_id)| MessageAuthorView {
                message_id,
                user_id,
            })
            .collect())
    }

    async fn append_group_message(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        actor_user_id: UserId,
    ) -> Result<Message, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        if !session.group_chat {
            return Err(StoreError::Conflict(
                "messages can only be appended to group chats".to_owned(),
            ));
        }
        let participants = sessions::list_participants(&mut tx, session_id).await?;
        if !participants
            .iter()
            .any(|participant| participant.user_id == actor_user_id)
        {
            return Err(StoreError::Conflict(
                "user is not a participant in this group chat".to_owned(),
            ));
        }
        let session_title = session.title.clone();
        let row = messages::insert_with_author(
            &mut tx,
            messages::NewMessage {
                session_id,
                role: Role::User,
                parts,
                run_id: None,
            },
            Some(actor_user_id),
        )
        .await?;
        notify_group_message(&mut tx, session_id, space_id, actor_user_id, &session_title).await?;
        tx.commit().await?;
        Ok(message_view(row))
    }

    async fn list_session_read_cursors(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
    ) -> Result<Vec<SessionReadCursorView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = group_chat::list_read_cursors(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(read_cursor_view).collect())
    }

    async fn mark_session_read(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        user_id: UserId,
        message_id: MessageId,
    ) -> Result<SessionReadCursorView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = group_chat::mark_read(&mut tx, session_id, user_id, message_id).await?;
        tx.commit().await?;
        Ok(read_cursor_view(row))
    }

    async fn search_sessions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: SessionFilter,
        query: &str,
    ) -> Result<Vec<SessionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = sessions::search(
            &mut tx,
            Some(space_id),
            filter.project_id,
            filter.archived,
            query,
            filter.limit.clamp(1, sessions::MAX_LIST_LIMIT),
            filter.offset.max(0),
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(session_view).collect())
    }

    async fn search_workspace(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        query: &str,
        limit: i64,
    ) -> Result<WorkspaceSearchView, StoreError> {
        let query = query.trim();
        let limit = limit.clamp(1, 20) as usize;
        if query.is_empty() {
            return Ok(WorkspaceSearchView::default());
        }
        let needle = query.to_lowercase();
        let mut tx = self.begin(tenant_id).await?;

        let mut session_rows = sessions::search(
            &mut tx,
            Some(space_id),
            None,
            Some(false),
            query,
            limit as i64,
            0,
        )
        .await?;
        session_rows.extend(
            sessions::search(
                &mut tx,
                Some(space_id),
                None,
                Some(true),
                query,
                limit as i64,
                0,
            )
            .await?,
        );
        session_rows.sort_by_key(|row| std::cmp::Reverse(row.updated_at));
        session_rows.truncate(limit);
        let sessions = session_rows.into_iter().map(session_view).collect();

        let mut projects = Vec::new();
        for row in projects::list(&mut tx, Some(space_id), projects::MAX_LIST_LIMIT).await? {
            if !text_matches(&row.name, &needle) && !text_matches(&row.instructions, &needle) {
                continue;
            }
            match project_view_for_actor(&mut tx, row).await {
                Ok(view) => projects.push(view),
                Err(error) if error.is_not_found() => continue,
                Err(error) => return Err(error),
            }
            if projects.len() >= limit {
                break;
            }
        }

        let artifacts = artifacts::list_for_space(&mut tx, space_id)
            .await?
            .into_iter()
            .filter(|row| {
                text_matches(&row.title, &needle)
                    || text_matches(&row.content, &needle)
                    || text_matches(&row.language, &needle)
            })
            .take(limit)
            .map(artifact_view)
            .collect();

        let files = user_files::list(
            &mut tx,
            space_id,
            user_id,
            None,
            user_files::MAX_LIST_LIMIT,
            0,
        )
        .await?
        .into_iter()
        .filter(|row| {
            text_matches(&row.name, &needle)
                || text_matches(&row.mime, &needle)
                || text_matches(&row.kind, &needle)
        })
        .take(limit)
        .map(user_file_view)
        .collect();

        let documents = documents::list(
            &mut tx,
            Some(space_id),
            None,
            None,
            documents::MAX_LIST_LIMIT,
        )
        .await?
        .into_iter()
        .filter(|row| text_matches(&row.name, &needle) || text_matches(&row.mime, &needle))
        .take(limit)
        .map(document_view)
        .collect();

        tx.commit().await?;

        let knowledge = self
            .search_knowledge(
                tenant_id,
                space_id,
                KnowledgeSearchRequest {
                    query: query.to_owned(),
                    collection_id: None,
                    project_id: None,
                    top_k: limit as i64,
                },
            )
            .await?;

        Ok(WorkspaceSearchView {
            query: query.to_owned(),
            sessions,
            projects,
            artifacts,
            files,
            documents,
            knowledge,
        })
    }

    async fn list_messages(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = messages::list_recent_by_session(&mut tx, session_id, limit).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(message_view).collect())
    }

    async fn list_messages_before(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: MessageId,
        limit: i64,
    ) -> Result<Vec<Message>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows =
            messages::list_recent_before_message(&mut tx, session_id, before_message_id, limit)
                .await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(message_view).collect())
    }

    async fn list_session_turns(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        limit: i64,
    ) -> Result<SessionTurnPageView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let total = messages::count_turns_by_session(&mut tx, session_id).await?;
        let rows =
            messages::list_recent_turns_before(&mut tx, session_id, before_message_id, limit)
                .await?;
        tx.commit().await?;
        Ok(SessionTurnPageView {
            total,
            turns: rows.into_iter().map(session_turn_view).collect(),
        })
    }

    async fn predict_session_message(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        model: Option<&str>,
    ) -> Result<PredictionView, PredictionError> {
        let selector = normalize_agent_draft_model(model, &self.model)?;
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id).into());
        }
        let settings = integrations::get_space_settings(&mut tx, space_id).await?;
        if !model_is_allowed(&settings.allowed_models, &selector) {
            return Err(PredictionError::InvalidInput(format!(
                "model {selector} is not allowed in this space"
            )));
        }
        let rows = messages::list_recent_by_session(&mut tx, session_id, 12).await?;
        tx.commit().await?;
        let messages: Vec<Message> = rows.into_iter().map(message_view).collect();
        if messages
            .last()
            .is_none_or(|message| message.role != Role::Assistant)
        {
            return Ok(PredictionView {
                suggestion: None,
                model: selector,
            });
        }
        let transcript = prediction_transcript(&messages);
        if transcript.trim().is_empty() {
            return Ok(PredictionView {
                suggestion: None,
                model: selector,
            });
        }
        let provider = self
            .resolve_agent_draft_provider(tenant_id, space_id, &selector)
            .await?;
        let suggestion = predict_with_provider(provider, &selector, &transcript).await?;
        Ok(PredictionView {
            suggestion: Some(suggestion),
            model: selector,
        })
    }

    async fn export_session(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<SessionExportData, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = messages::list_all_by_session(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(SessionExportData {
            session: session_view(session),
            messages: rows.into_iter().map(message_view).collect(),
        })
    }

    async fn search_compliance(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        filter: ComplianceSearchFilter,
    ) -> Result<ComplianceExportView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = compliance::search(
            &mut tx,
            space_id,
            &compliance::ComplianceFilter {
                query: filter.query.clone(),
                from: filter.from,
                to: filter.to,
                user_id: filter.user_id,
                session_id: filter.session_id,
                limit: filter.limit,
            },
        )
        .await?;
        let legal_hold = integrations::is_legal_hold_enabled(&mut tx, space_id).await?;
        tx.commit().await?;
        let conversations = rows
            .into_iter()
            .map(|conversation| ComplianceConversationView {
                id: conversation.session.id,
                title: conversation.session.title,
                project_id: conversation.session.project_id,
                temporary: conversation.session.temporary,
                group_chat: conversation.session.group_chat,
                branched: conversation.session.parent_session_id.is_some(),
                created_by_user_id: conversation.session.created_by_user_id,
                created_by_email: conversation.created_by_email,
                created_by_display_name: conversation.created_by_display_name,
                created_at: conversation.session.created_at,
                updated_at: conversation.session.updated_at,
                messages: conversation
                    .messages
                    .into_iter()
                    .map(|message| ComplianceMessageView {
                        id: message.message.id,
                        role: message.message.role,
                        parts: message.message.parts,
                        run_id: message.message.run_id,
                        created_by_user_id: message.message.created_by_user_id,
                        created_by_email: message.created_by_email,
                        created_by_display_name: message.created_by_display_name,
                        created_at: message.message.created_at,
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        Ok(ComplianceExportView {
            exported_at: Utc::now(),
            tenant_id,
            space_id,
            legal_hold,
            filters: ComplianceFilterView {
                query: filter.query,
                from: filter.from,
                to: filter.to,
                user_id: filter.user_id,
                session_id: filter.session_id,
            },
            total_results: conversations.len(),
            conversations,
        })
    }

    async fn create_run(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<RunView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;

        // The session has to exist in the caller's space: a principal may not
        // start a run in a session of another space of the same tenant.
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let actor_user_id = options.actor_user_id;
        let (agent_id, selected_model, budget) = self
            .resolve_run_config(&mut tx, space_id, session.project_id, options)
            .await?;
        let run_mode = budget
            .as_ref()
            .and_then(|value| value.get("mode"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let goal_id = budget
            .as_ref()
            .filter(|value| value.get("mode").and_then(serde_json::Value::as_str) == Some("goal"))
            .and_then(|value| value.get("goal_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|value| value.parse::<Uuid>().ok());
        let prepared_goal = match goal_id {
            Some(goal_id) => Some(
                goals::prepare_existing_run(
                    &mut tx,
                    goal_id,
                    session_id,
                    &goals::GoalRunConfig {
                        model: selected_model.clone(),
                        budget: budget.clone().unwrap_or_else(|| serde_json::json!({})),
                        agent_id,
                        actor_user_id,
                    },
                )
                .await?,
            ),
            None => None,
        };
        if prepared_goal.is_none() && run_mode.as_deref() != Some("goal") {
            goals::pause_for_other_activity(&mut tx, session_id, actor_user_id).await?;
        }
        let run_model = prepared_goal
            .as_ref()
            .map(|prepared| prepared.goal.model.as_str())
            .unwrap_or(selected_model.as_str());
        let run_agent_id = prepared_goal
            .as_ref()
            .and_then(|prepared| prepared.goal.agent_id)
            .or(agent_id);
        let run_actor_id = prepared_goal
            .as_ref()
            .and_then(|prepared| prepared.goal.acting_user_id)
            .or(actor_user_id);
        let run_budget = prepared_goal
            .as_ref()
            .map(|prepared| goals::run_budget(&prepared.goal, &prepared.step))
            .or(budget);

        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id,
                parent_run_id: None,
                agent_id: run_agent_id,
                created_by_user_id: run_actor_id.or(session.created_by_user_id),
                model: run_model,
                budget: run_budget,
            },
        )
        .await?;
        let run = if let Some(prepared) = prepared_goal {
            runs::bind_goal(&mut tx, run.id, prepared.goal.id, prepared.step.id).await?
        } else {
            run
        };

        // The user message is stamped with the run id so the worker can tell
        // this turn's input from the history (`lanting_agent::split_turn`).
        messages::insert_with_author(
            &mut tx,
            messages::NewMessage {
                session_id,
                role: Role::User,
                parts,
                run_id: Some(run.id),
            },
            actor_user_id,
        )
        .await?;
        if session.group_chat
            && let Some(actor_user_id) = actor_user_id
        {
            notify_group_message(&mut tx, session_id, space_id, actor_user_id, &session.title)
                .await?;
        }

        tx.commit().await?;

        Ok(run_view(run))
    }

    async fn list_plans(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<PlanView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = plans::list_for_session(&mut tx, session_id).await?;
        let mut views = Vec::with_capacity(rows.len());
        for row in rows {
            views.push(plan_view(&mut tx, row).await?);
        }
        tx.commit().await?;
        Ok(views)
    }

    async fn update_plan(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        plan_id: Uuid,
        input: PlanInputView,
    ) -> Result<PlanView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = plans::get(&mut tx, plan_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("plan", plan_id));
        }
        let (row, _) = plans::update_draft(&mut tx, plan_id, &plan_input(input)).await?;
        let view = plan_view(&mut tx, row).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn confirm_plan(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        plan_id: Uuid,
        options: RunOptions,
    ) -> Result<PlanGoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = plans::get(&mut tx, plan_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("plan", plan_id));
        }
        let session = sessions::get(&mut tx, current.session_id).await?;
        let actor_user_id = options.actor_user_id.or(current.created_by_user_id);
        let (agent_id, model, budget) = self
            .resolve_run_config(
                &mut tx,
                space_id,
                session.project_id,
                RunOptions {
                    actor_user_id,
                    ..options
                },
            )
            .await?;
        let config = goals::GoalRunConfig {
            model,
            budget: budget.unwrap_or_else(|| serde_json::json!({})),
            agent_id,
            actor_user_id,
        };
        let (plan, prepared) = goals::confirm_plan_and_start(&mut tx, plan_id, &config).await?;
        let plan = plan_view(&mut tx, plan).await?;
        let goal = goal_view(&mut tx, prepared.goal).await?;
        tx.commit().await?;
        Ok(PlanGoalView { plan, goal })
    }

    async fn list_goals(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<GoalView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = goals::list_for_session(&mut tx, session_id).await?;
        let mut views = Vec::with_capacity(rows.len());
        for row in rows {
            views.push(goal_view(&mut tx, row).await?);
        }
        tx.commit().await?;
        Ok(views)
    }

    async fn update_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        input: GoalInputView,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let (row, _) = goals::update_editable(&mut tx, goal_id, &goal_input(input)).await?;
        let view = goal_view(&mut tx, row).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn start_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        options: RunOptions,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let session = sessions::get(&mut tx, current.session_id).await?;
        let actor_user_id = options
            .actor_user_id
            .or(current.created_by_user_id)
            .or(current.acting_user_id);
        let (agent_id, model, budget) = self
            .resolve_run_config(
                &mut tx,
                space_id,
                session.project_id,
                RunOptions {
                    actor_user_id,
                    ..options
                },
            )
            .await?;
        let prepared = goals::start(
            &mut tx,
            goal_id,
            &goals::GoalRunConfig {
                model,
                budget: budget.unwrap_or_else(|| serde_json::json!({})),
                agent_id,
                actor_user_id,
            },
        )
        .await?;
        let view = goal_view(&mut tx, prepared.goal).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn resume_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        options: RunOptions,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let session = sessions::get(&mut tx, current.session_id).await?;
        let actor_user_id = options
            .actor_user_id
            .or(current.created_by_user_id)
            .or(current.acting_user_id);
        let (agent_id, model, budget) = self
            .resolve_run_config(
                &mut tx,
                space_id,
                session.project_id,
                RunOptions {
                    actor_user_id,
                    ..options
                },
            )
            .await?;
        let prepared = goals::resume(
            &mut tx,
            goal_id,
            &goals::GoalRunConfig {
                model,
                budget: budget.unwrap_or_else(|| serde_json::json!({})),
                agent_id,
                actor_user_id,
            },
        )
        .await?;
        let view = goal_view(&mut tx, prepared.goal).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn pause_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let row = goals::pause(&mut tx, goal_id, Some(actor_user_id)).await?;
        let view = goal_view(&mut tx, row).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn cancel_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let row = goals::cancel(&mut tx, goal_id, Some(actor_user_id)).await?;
        let view = goal_view(&mut tx, row).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn complete_goal(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        goal_id: Uuid,
        actor_user_id: UserId,
    ) -> Result<GoalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = goals::get(&mut tx, goal_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("goal", goal_id));
        }
        let row = goals::complete(&mut tx, goal_id, Some(actor_user_id)).await?;
        let view = goal_view(&mut tx, row).await?;
        tx.commit().await?;
        Ok(view)
    }

    async fn create_branch(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        before_message_id: Option<MessageId>,
        parts: &[Part],
        options: RunOptions,
    ) -> Result<SessionBranchView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let source = sessions::get(&mut tx, session_id).await?;
        if source.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let actor_user_id = options.actor_user_id;
        let (agent_id, selected_model, budget) = self
            .resolve_run_config(&mut tx, space_id, source.project_id, options)
            .await?;

        let copied = messages::list_before_message(&mut tx, session_id, before_message_id).await?;
        let branch_point_index = i32::try_from(copied.len()).ok();
        let root_id = source.parent_session_id.unwrap_or(source.id);
        let branch = sessions::create_branch(
            &mut tx,
            sessions::NewBranchSession {
                space_id,
                project_id: source.project_id,
                title: &source.title,
                temporary: source.temporary,
                group_chat: source.group_chat,
                created_by_user_id: source.created_by_user_id,
                parent_session_id: root_id,
                branch_point_message_id: before_message_id,
                branch_point_index,
            },
        )
        .await?;
        if source.group_chat {
            sessions::copy_participants(&mut tx, session_id, branch.id).await?;
        }
        for message in copied {
            messages::insert_with_author(
                &mut tx,
                messages::NewMessage {
                    session_id: branch.id,
                    role: message.role,
                    parts: &message.parts,
                    run_id: None,
                },
                message.created_by_user_id,
            )
            .await?;
        }
        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: branch.id,
                parent_run_id: None,
                agent_id,
                created_by_user_id: actor_user_id.or(source.created_by_user_id),
                model: &selected_model,
                budget,
            },
        )
        .await?;
        messages::insert_with_author(
            &mut tx,
            messages::NewMessage {
                session_id: branch.id,
                role: Role::User,
                parts,
                run_id: Some(run.id),
            },
            actor_user_id,
        )
        .await?;
        tx.commit().await?;
        Ok(SessionBranchView {
            session: session_view(branch),
            run: run_view(run),
        })
    }

    async fn session_family(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionFamilyView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = sessions::family(&mut tx, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(session_family_view).collect())
    }

    async fn list_message_feedback(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
    ) -> Result<Vec<MessageFeedbackView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = feedback::list_for_session(&mut tx, session_id, user_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(feedback_view).collect())
    }

    async fn set_message_feedback(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        message_id: MessageId,
        user_id: UserId,
        rating: Option<i16>,
        reason: &str,
    ) -> Result<Option<MessageFeedbackView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let view = match rating {
            Some(rating) => {
                let row =
                    feedback::set(&mut tx, space_id, message_id, user_id, rating, reason).await?;
                Some(feedback_view(row))
            }
            None => {
                feedback::clear(&mut tx, space_id, message_id, user_id).await?;
                None
            }
        };
        tx.commit().await?;
        Ok(view)
    }

    async fn create_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<SessionShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = shares::create(
            &mut tx,
            shares::NewShare {
                space_id,
                session_id,
                created_by_user_id: Some(user_id),
                token_hash,
                expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(share_view(row))
    }

    async fn list_session_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<SessionShareView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = shares::list_for_session(&mut tx, space_id, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(share_view).collect())
    }

    async fn revoke_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<SessionShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = shares::revoke(&mut tx, space_id, share_id).await?;
        tx.commit().await?;
        Ok(share_view(row))
    }

    async fn public_session_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicSessionShareView>, StoreError> {
        let Some(share) = self.store.lookup_session_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(share.tenant_id).await?;
        let session = match sessions::get(&mut tx, share.session_id).await {
            Ok(session) => session,
            Err(StoreError::NotFound { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        if session.space_id != share.space_id || session.temporary || session.locked {
            return Ok(None);
        }
        let rows = messages::list_all_by_session(&mut tx, session.id).await?;
        tx.commit().await?;
        let messages = rows
            .into_iter()
            .filter_map(|message| {
                let role = match message.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                    _ => return None,
                };
                let text = message
                    .parts
                    .into_iter()
                    .filter_map(|part| match part {
                        Part::Text { text } | Part::Attachment { text, .. } => Some(text),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let text = text.trim().to_owned();
                (!text.is_empty()).then_some(PublicShareMessage {
                    role: role.to_owned(),
                    text,
                    created_at: message.created_at,
                })
            })
            .collect();
        Ok(Some(PublicSessionShareView {
            title: if session.title.trim().is_empty() {
                "Lanting conversation".to_owned()
            } else {
                session.title
            },
            created_at: session.created_at,
            messages,
        }))
    }

    async fn fork_session_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<Option<SessionView>, StoreError> {
        let Some(shared) = self.public_session_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id,
                project_id: None,
                title: &shared.title,
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user_id),
            },
        )
        .await?;
        for message in shared.messages {
            let role = if message.role == "user" {
                Role::User
            } else {
                Role::Assistant
            };
            messages::insert(
                &mut tx,
                messages::NewMessage {
                    session_id: session.id,
                    role,
                    parts: &[Part::Text { text: message.text }],
                    run_id: None,
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(Some(session_view(session)))
    }

    async fn generated_media(
        &self,
        token_hash: &str,
    ) -> Result<Option<media::GeneratedMediaContent>, StoreError> {
        self.store.lookup_generated_media(token_hash).await
    }

    async fn list_tasks(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ScheduledTaskView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = tasks::list(&mut tx, space_id).await?;
        let webhooks = task_webhooks::list_active_for_space(&mut tx, space_id).await?;
        tx.commit().await?;
        let webhooks: HashMap<Uuid, lanting_store::TaskWebhookRow> =
            webhooks.into_iter().map(|row| (row.task_id, row)).collect();
        Ok(rows
            .into_iter()
            .map(|row| {
                let webhook = webhooks.get(&row.id);
                task_view(row, webhook)
            })
            .collect())
    }

    async fn create_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewTaskInput,
    ) -> Result<ScheduledTaskView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        if let Some(project_id) = input.project_id {
            let project = projects::get(&mut tx, project_id).await?;
            if project.space_id != space_id {
                return Err(StoreError::not_found("project", project_id));
            }
        }
        if let Some(session_id) = input.session_id {
            let session = sessions::get(&mut tx, session_id).await?;
            if session.space_id != space_id {
                return Err(StoreError::not_found("session", session_id));
            }
        }
        let row = tasks::create(
            &mut tx,
            tasks::NewTask {
                space_id,
                project_id: input.project_id,
                session_id: input.session_id,
                agent_id: input.agent_id,
                user_id: Some(user_id),
                name: &input.name,
                prompt: &input.prompt,
                model: input.model.as_deref(),
                schedule: schedule::ScheduleSpec {
                    kind: schedule::ScheduleKind::from_db(&input.schedule_kind).ok_or_else(
                        || {
                            StoreError::Conflict(format!(
                                "unknown schedule_kind `{}`",
                                input.schedule_kind
                            ))
                        },
                    )?,
                    timezone: input.timezone,
                    interval_minutes: input.interval_minutes,
                    run_time: input.run_time,
                    weekdays: input.weekdays,
                    day_of_month: input.day_of_month,
                    run_at: input.run_at,
                },
                source_kind: &input.source_kind,
                enabled: input.enabled,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(task_view(row, None))
    }

    async fn update_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        patch: TaskPatch,
    ) -> Result<ScheduledTaskView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = tasks::get(&mut tx, task_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        let row = tasks::update(
            &mut tx,
            task_id,
            tasks::TaskPatch {
                name: patch.name.as_deref(),
                prompt: patch.prompt.as_deref(),
                model: patch.model.as_ref().map(|value| value.as_deref()),
                agent_id: patch.agent_id,
                schedule_kind: patch.schedule_kind.as_deref(),
                interval_minutes: patch.interval_minutes,
                timezone: patch.timezone.as_deref(),
                run_time: patch.run_time,
                weekdays: patch.weekdays.as_deref(),
                day_of_month: patch.day_of_month,
                run_at: patch.run_at,
                enabled: patch.enabled,
            },
        )
        .await?;
        let webhook = task_webhooks::get_active(&mut tx, space_id, task_id).await?;
        tx.commit().await?;
        Ok(task_view(row, webhook.as_ref()))
    }

    async fn delete_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = tasks::get(&mut tx, task_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        ensure_deletions_allowed(&mut tx, space_id).await?;
        tasks::delete(&mut tx, task_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_pulse_digests(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<Vec<PulseDigestView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = pulse::list_for_user(&mut tx, space_id, user_id, limit).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(pulse_view).collect())
    }

    async fn generate_pulse_digest(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<PulseDigestView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let recalled = memories::recall(&mut tx, space_id, Some(user_id), 5).await?;
        let recent_sessions = sessions::list(
            &mut tx,
            sessions::SessionFilter {
                space_id: Some(space_id),
                project_id: None,
                archived: Some(false),
                limit: 5,
                offset: 0,
            },
        )
        .await?;
        let mut upcoming: Vec<_> = tasks::list(&mut tx, space_id)
            .await?
            .into_iter()
            .filter(|task| task.enabled && task.next_run_at.is_some())
            .collect();
        upcoming.sort_by_key(|task| task.next_run_at);
        upcoming.truncate(5);

        let mut items = Vec::new();
        for session in &recent_sessions {
            items.push(PulseItemView {
                kind: "session".to_owned(),
                title: if session.title.trim().is_empty() {
                    "未命名会话".to_owned()
                } else {
                    session.title.clone()
                },
                detail: format!("最近更新 · {}", session.updated_at.format("%m-%d %H:%M")),
                link: Some(format!("session:{}", session.id)),
            });
        }
        for memory in &recalled {
            items.push(PulseItemView {
                kind: "memory".to_owned(),
                title: "长期记忆".to_owned(),
                detail: memory.clone(),
                link: None,
            });
        }
        for task in &upcoming {
            items.push(PulseItemView {
                kind: "task".to_owned(),
                title: task.name.clone(),
                detail: format!(
                    "下次运行 · {}",
                    task.next_run_at
                        .map(|time| time.format("%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "待定".to_owned())
                ),
                link: Some(format!("task:{}", task.id)),
            });
        }
        if items.is_empty() {
            items.push(PulseItemView {
                kind: "tip".to_owned(),
                title: "开始使用 Pulse".to_owned(),
                detail: "创建会话、保存记忆或添加定时任务后，Pulse 会在这里汇总。".to_owned(),
                link: None,
            });
        }
        let title = format!("Pulse · {}", Utc::now().format("%Y-%m-%d"));
        let summary = format!(
            "{} 个最近会话 · {} 条记忆 · {} 个待办",
            recent_sessions.len(),
            recalled.len(),
            upcoming.len()
        );
        let items_value = serde_json::to_value(&items)?;
        let row = pulse::create(
            &mut tx,
            pulse::NewPulseDigest {
                space_id,
                user_id,
                title: &title,
                summary: &summary,
                items: items_value,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(pulse_view(row))
    }

    async fn mark_pulse_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: Uuid,
    ) -> Result<PulseDigestView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = pulse::mark_read(&mut tx, space_id, user_id, id).await?;
        tx.commit().await?;
        Ok(pulse_view(row))
    }

    async fn list_notifications(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<Vec<NotificationView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = notifications::list_for_user(&mut tx, space_id, user_id, limit).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(notification_view).collect())
    }

    async fn get_activity(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        limit: i64,
    ) -> Result<ActivityView, StoreError> {
        let limit = limit.clamp(1, 50) as usize;
        let mut tx = self.begin(tenant_id).await?;
        let run_rows =
            runs::list_recent_for_space(&mut tx, space_id, user_id, (limit * 2) as i64).await?;
        let task_rows = tasks::list(&mut tx, space_id).await?;
        let notification_rows =
            notifications::list_for_user(&mut tx, space_id, user_id, limit as i64).await?;

        let mut working = Vec::new();
        let mut done = Vec::new();
        for row in run_rows {
            let title = sessions::get(&mut tx, row.session_id)
                .await
                .map(|session| session.title)
                .ok()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "会话运行".to_owned());
            let status = run_status_label(row.status);
            let item = ActivityItemView {
                id: row.id.to_string(),
                kind: "run".to_owned(),
                title,
                detail: format!("{} · {}", row.model, status),
                status: status.to_owned(),
                session_id: Some(row.session_id),
                run_id: Some(row.id),
                task_id: None,
                link: Some(format!("session:{}", row.session_id)),
                occurred_at: row.finished_at.unwrap_or(row.created_at),
                due_at: None,
            };
            if run_is_active(row.status) {
                working.push(item);
            } else {
                done.push(item);
            }
        }
        working.truncate(limit);
        done.truncate(limit);

        let mut watching = Vec::new();
        for row in task_rows
            .into_iter()
            .filter(|row| row.user_id == Some(user_id) && row.enabled)
        {
            let next = row
                .next_run_at
                .map(|value| value.to_rfc3339())
                .unwrap_or_else(|| "未安排".to_owned());
            let detail = if row.schedule_kind == "webhook" {
                format!("{} · 等待触发", row.schedule_kind)
            } else {
                format!("{} · 下次 {}", row.schedule_kind, next)
            };
            watching.push(ActivityItemView {
                id: row.id.to_string(),
                kind: "task".to_owned(),
                title: row.name,
                detail,
                status: "watching".to_owned(),
                session_id: row.session_id,
                run_id: row.last_run_id,
                task_id: Some(row.id),
                link: None,
                occurred_at: row.created_at,
                due_at: row.next_run_at,
            });
        }
        watching.truncate(limit);

        let reminders = notification_rows
            .into_iter()
            .take(limit)
            .map(|row| ActivityItemView {
                id: row.id.to_string(),
                kind: "notification".to_owned(),
                title: row.title,
                detail: row.body,
                status: if row.read_at.is_some() {
                    "read".to_owned()
                } else {
                    "unread".to_owned()
                },
                session_id: None,
                run_id: None,
                task_id: None,
                link: row.link,
                occurred_at: row.created_at,
                due_at: None,
            })
            .collect();

        tx.commit().await?;
        Ok(ActivityView {
            working,
            done,
            watching,
            reminders,
        })
    }

    async fn mark_notification_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: Uuid,
    ) -> Result<NotificationView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = notifications::mark_read(&mut tx, space_id, user_id, id).await?;
        tx.commit().await?;
        Ok(notification_view(row))
    }

    async fn mark_all_notifications_read(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<u64, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let changed = notifications::mark_all_read(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(changed)
    }

    async fn trigger_task(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<ScheduledTaskView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = tasks::get(&mut tx, task_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        let row = tasks::trigger_now(&mut tx, task_id).await?;
        let webhook = task_webhooks::get_active(&mut tx, space_id, task_id).await?;
        tx.commit().await?;
        Ok(task_view(row, webhook.as_ref()))
    }

    async fn create_task_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<TaskWebhookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = task_webhooks::create_or_rotate(
            &mut tx,
            task_webhooks::NewTaskWebhook {
                space_id,
                task_id,
                created_by_user_id: Some(user_id),
                token_hash,
            },
        )
        .await?;
        audit::record(
            &mut tx,
            space_id,
            user_id,
            "task.webhook.create",
            &task_id.to_string(),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(task_webhook_view(&row))
    }

    async fn revoke_task_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
        user_id: UserId,
    ) -> Result<TaskWebhookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = task_webhooks::revoke(&mut tx, space_id, task_id).await?;
        audit::record(
            &mut tx,
            space_id,
            user_id,
            "task.webhook.revoke",
            &task_id.to_string(),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(TaskWebhookView {
            task_id,
            configured: false,
            created_at: None,
            last_triggered_at: row.and_then(|row| row.last_triggered_at),
        })
    }

    async fn trigger_task_webhook(
        &self,
        token_hash: &str,
        payload: &serde_json::Value,
    ) -> Result<bool, StoreError> {
        let Some(webhook) = self.store.lookup_task_webhook(token_hash).await? else {
            return Ok(false);
        };
        let mut tx = self.begin(webhook.tenant_id).await?;
        let Some(active) =
            task_webhooks::get_active(&mut tx, webhook.space_id, webhook.task_id).await?
        else {
            return Ok(false);
        };
        if active.id != webhook.id {
            return Ok(false);
        }
        let Ok(task) = tasks::get(&mut tx, webhook.task_id).await else {
            return Ok(false);
        };
        if task.space_id != webhook.space_id || !task.enabled {
            return Ok(false);
        }

        let existing_session = match task.session_id {
            Some(session_id) => sessions::get(&mut tx, session_id)
                .await
                .ok()
                .filter(|session| {
                    session.space_id == task.space_id && !session.temporary && !session.archived
                }),
            None => None,
        };
        let effective_project_id = match existing_session.as_ref() {
            Some(session) => session.project_id,
            None => task.project_id,
        };
        let now = Utc::now();
        let (agent_id, selected_model, budget) = self
            .resolve_run_config(
                &mut tx,
                task.space_id,
                effective_project_id,
                RunOptions {
                    model: task.model.clone(),
                    agent_id: task.agent_id,
                    budget: Some(serde_json::json!({
                        "task_id": task.id.to_string(),
                        "trigger": if task.source_kind == "connector" { "connector" } else { "webhook" }
                    })),
                    actor_user_id: task.user_id,
                },
            )
            .await?;
        let session_id = match existing_session {
            Some(session) => session.id,
            None => {
                sessions::create(
                    &mut tx,
                    sessions::NewSession {
                        space_id: task.space_id,
                        project_id: effective_project_id,
                        title: &task.name,
                        temporary: false,
                        group_chat: false,
                        created_by_user_id: task.user_id,
                    },
                )
                .await?
                .id
            }
        };
        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id,
                parent_run_id: None,
                agent_id,
                created_by_user_id: task.user_id,
                model: &selected_model,
                budget,
            },
        )
        .await?;
        let parts = [Part::Text {
            text: task_webhook_prompt(&task.prompt, payload),
        }];
        messages::insert_with_author(
            &mut tx,
            messages::NewMessage {
                session_id,
                role: Role::User,
                parts: &parts,
                run_id: Some(run.id),
            },
            task.user_id,
        )
        .await?;
        tasks::record_run(&mut tx, task.id, run.id, now).await?;
        task_webhooks::record_trigger(&mut tx, webhook.id, now).await?;
        if let Some(user_id) = task.user_id {
            let link = format!("session:{session_id}");
            notifications::create(
                &mut tx,
                notifications::NewNotification {
                    space_id: task.space_id,
                    user_id,
                    kind: "task",
                    title: "Webhook 任务已运行",
                    body: &task.name,
                    link: Some(&link),
                },
            )
            .await?;
            audit::record(
                &mut tx,
                task.space_id,
                user_id,
                "task.webhook.trigger",
                &task.id.to_string(),
                Some(serde_json::json!({"run_id": run.id.to_string()})),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn create_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        task_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<TaskShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = task_shares::create(
            &mut tx,
            task_shares::NewTaskShare {
                space_id,
                task_id,
                created_by_user_id: Some(user_id),
                token_hash,
                expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(task_share_view(row))
    }

    async fn list_task_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        task_id: Uuid,
    ) -> Result<Vec<TaskShareView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let task = tasks::get(&mut tx, task_id).await?;
        if task.space_id != space_id {
            return Err(StoreError::not_found("scheduled_task", task_id));
        }
        let rows = task_shares::list_for_task(&mut tx, space_id, task_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(task_share_view).collect())
    }

    async fn revoke_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<TaskShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = task_shares::revoke(&mut tx, space_id, share_id).await?;
        tx.commit().await?;
        Ok(task_share_view(row))
    }

    async fn public_task_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicTaskShareView>, StoreError> {
        let Some(share) = self.store.lookup_task_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(share.tenant_id).await?;
        let Some(task) = task_shares::snapshot(&mut tx, share.space_id, share.task_id).await?
        else {
            return Ok(None);
        };
        tx.commit().await?;
        Ok(Some(public_task_share_view(&share, &task)))
    }

    async fn import_task_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<ScheduledTaskView, StoreError> {
        let share = self
            .store
            .lookup_task_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("task_share", "token"))?;
        let mut source = self.store.begin_tenant(share.tenant_id).await?;
        let task = task_shares::snapshot(&mut source, share.space_id, share.task_id)
            .await?
            .ok_or_else(|| StoreError::not_found("task_share", share.id))?;
        source.commit().await?;

        let kind = schedule::ScheduleKind::from_db(&task.schedule_kind).ok_or_else(|| {
            StoreError::Conflict(format!("unknown schedule_kind `{}`", task.schedule_kind))
        })?;
        let schedule = schedule::ScheduleSpec {
            kind,
            timezone: task.timezone.clone(),
            interval_minutes: task.interval_minutes,
            run_time: task.run_time,
            weekdays: task
                .weekdays
                .iter()
                .filter_map(|day| u8::try_from(*day).ok())
                .collect(),
            day_of_month: task.day_of_month.and_then(|day| u8::try_from(day).ok()),
            run_at: task.run_at,
        };
        let enabled = if kind == schedule::ScheduleKind::Webhook {
            true
        } else {
            schedule::next_run_after(&schedule, Utc::now())
                .map_err(StoreError::Conflict)?
                .is_some()
        };

        let mut target = self.begin(tenant_id).await?;
        let settings = integrations::get_space_settings(&mut target, space_id).await?;
        let model = task
            .model
            .clone()
            .filter(|model| model_is_allowed(&settings.allowed_models, model));
        let row = tasks::create(
            &mut target,
            tasks::NewTask {
                space_id,
                project_id: None,
                session_id: None,
                agent_id: None,
                user_id: Some(user_id),
                name: &task.name,
                prompt: &task.prompt,
                model: model.as_deref(),
                schedule,
                source_kind: "task",
                enabled,
            },
        )
        .await?;
        target.commit().await?;
        Ok(task_view(row, None))
    }

    async fn list_artifacts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
    ) -> Result<Vec<ArtifactView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let session = sessions::get(&mut tx, session_id).await?;
        if session.space_id != space_id {
            return Err(StoreError::not_found("session", session_id));
        }
        let rows = artifacts::list_for_session(&mut tx, space_id, session_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(artifact_view).collect())
    }

    async fn list_space_artifacts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<ArtifactView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = artifacts::list_for_space(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .take(limit.clamp(1, 200) as usize)
            .map(artifact_view)
            .collect())
    }

    async fn get_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<ArtifactView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifacts::get(&mut tx, artifact_id).await?;
        if row.space_id != space_id {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        tx.commit().await?;
        Ok(artifact_view(row))
    }

    async fn artifact_can_write(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let can_write = artifacts::can_write(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(can_write)
    }

    async fn create_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: UserId,
        input: NewArtifactInput,
    ) -> Result<ArtifactView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifacts::create(
            &mut tx,
            artifacts::NewArtifact {
                space_id,
                session_id,
                run_id: None,
                message_id: input.message_id,
                user_id: Some(user_id),
                title: &input.title,
                kind: &input.kind,
                language: &input.language,
                content: &input.content,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(artifact_view(row))
    }

    async fn update_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        patch: ArtifactPatch,
    ) -> Result<ArtifactView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = artifacts::get(&mut tx, artifact_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let row = artifacts::update(
            &mut tx,
            space_id,
            artifact_id,
            artifacts::ArtifactPatch {
                title: patch.title.as_deref(),
                language: patch.language.as_deref(),
                content: patch.content.as_deref(),
                user_id: patch.user_id,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(artifact_view(row))
    }

    async fn delete_artifact(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = artifacts::get(&mut tx, artifact_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        ensure_deletions_allowed(&mut tx, space_id).await?;
        artifacts::delete(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_artifact_comments(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactCommentView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = artifact_comments::list(&mut tx, space_id, artifact_id).await?;
        let mut views = Vec::with_capacity(rows.len());
        for row in rows {
            let author_name = users::get(&mut tx, row.user_id)
                .await
                .map(|user| user.display_name)
                .unwrap_or_else(|_| "Unknown".to_owned());
            views.push(artifact_comment_view(row, author_name));
        }
        tx.commit().await?;
        Ok(views)
    }

    async fn create_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        body: &str,
    ) -> Result<ArtifactCommentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifact_comments::create(&mut tx, space_id, artifact_id, user_id, body).await?;
        let author_name = users::get(&mut tx, user_id)
            .await
            .map(|user| user.display_name)
            .unwrap_or_else(|_| "Unknown".to_owned());
        tx.commit().await?;
        Ok(artifact_comment_view(row, author_name))
    }

    async fn resolve_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
        resolved: bool,
        user_id: UserId,
    ) -> Result<ArtifactCommentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifact_comments::set_resolved(
            &mut tx,
            space_id,
            artifact_id,
            comment_id,
            resolved,
            user_id,
        )
        .await?;
        let author_name = users::get(&mut tx, row.user_id)
            .await
            .map(|user| user.display_name)
            .unwrap_or_else(|_| "Unknown".to_owned());
        tx.commit().await?;
        Ok(artifact_comment_view(row, author_name))
    }

    async fn delete_artifact_comment(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        comment_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        artifact_comments::delete(&mut tx, space_id, artifact_id, comment_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_artifact_versions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactVersionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = artifacts::get(&mut tx, artifact_id).await?;
        if existing.space_id != space_id {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let rows = artifacts::list_versions(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(artifact_version_view).collect())
    }

    async fn restore_artifact_version(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        artifact_id: Uuid,
        version: i32,
    ) -> Result<ArtifactView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row =
            artifacts::restore_version(&mut tx, space_id, artifact_id, version, Some(user_id))
                .await?;
        tx.commit().await?;
        Ok(artifact_view(row))
    }

    async fn create_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        artifact_id: Uuid,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ArtifactShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifact_shares::create(
            &mut tx,
            artifact_shares::NewArtifactShare {
                space_id,
                artifact_id,
                created_by_user_id: Some(user_id),
                token_hash,
                expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(artifact_share_view(row))
    }

    async fn create_artifact_export(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: ArtifactExportInput<'_>,
    ) -> Result<ArtifactView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let artifact = artifacts::get(&mut tx, input.artifact_id).await?;
        if artifact.space_id != space_id {
            return Err(StoreError::not_found("artifact", input.artifact_id));
        }
        artifact_exports::create(
            &mut tx,
            artifact_exports::NewArtifactExport {
                space_id,
                artifact_id: input.artifact_id,
                created_by_user_id: Some(input.user_id),
                token_hash: input.token_hash,
                format: input.format,
                expires_at: input.expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(artifact_view(artifact))
    }

    async fn public_artifact_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<ArtifactExportDownloadView>, StoreError> {
        let Some(ticket) = self.store.lookup_artifact_export(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(ticket.tenant_id).await?;
        let artifact = match artifacts::get(&mut tx, ticket.artifact_id).await {
            Ok(artifact) => artifact,
            Err(StoreError::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let session = sessions::get(&mut tx, artifact.session_id).await?;
        if session.locked {
            return Ok(None);
        }
        tx.commit().await?;
        if artifact.space_id != ticket.space_id {
            return Ok(None);
        }
        Ok(Some(ArtifactExportDownloadView {
            artifact: artifact_view(artifact),
            format: ticket.format,
        }))
    }

    async fn list_artifact_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Vec<ArtifactShareView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let artifact = artifacts::get(&mut tx, artifact_id).await?;
        if artifact.space_id != space_id {
            return Err(StoreError::not_found("artifact", artifact_id));
        }
        let rows = artifact_shares::list_for_artifact(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(artifact_share_view).collect())
    }

    async fn revoke_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ArtifactShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = artifact_shares::revoke(&mut tx, space_id, share_id).await?;
        tx.commit().await?;
        Ok(artifact_share_view(row))
    }

    async fn public_artifact_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicArtifactShareView>, StoreError> {
        let Some(share) = self.store.lookup_artifact_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(share.tenant_id).await?;
        let artifact = match artifacts::get(&mut tx, share.artifact_id).await {
            Ok(artifact) => artifact,
            Err(StoreError::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let session = sessions::get(&mut tx, artifact.session_id).await?;
        if session.locked {
            return Ok(None);
        }
        tx.commit().await?;
        if artifact.space_id != share.space_id {
            return Ok(None);
        }
        Ok(Some(PublicArtifactShareView {
            id: share.id,
            title: artifact.title,
            kind: artifact.kind,
            language: artifact.language,
            content: artifact.content,
            version: artifact.version,
            expires_at: share.expires_at,
            created_at: share.created_at,
        }))
    }

    async fn import_artifact_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<ImportedArtifactShareView, StoreError> {
        let share = self
            .store
            .lookup_artifact_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("artifact_share", "token"))?;
        let mut source = self.store.begin_tenant(share.tenant_id).await?;
        let artifact = artifacts::get(&mut source, share.artifact_id).await?;
        if sessions::get(&mut source, artifact.session_id)
            .await?
            .locked
        {
            return Err(StoreError::not_found("artifact_share", share.id));
        }
        source.commit().await?;
        if artifact.space_id != share.space_id {
            return Err(StoreError::not_found("artifact_share", share.id));
        }

        let mut target = self.begin(tenant_id).await?;
        let session = sessions::create(
            &mut target,
            sessions::NewSession {
                space_id,
                project_id: None,
                title: &artifact.title,
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user_id),
            },
        )
        .await?;
        let imported = artifacts::create(
            &mut target,
            artifacts::NewArtifact {
                space_id,
                session_id: session.id,
                run_id: None,
                message_id: None,
                user_id: Some(user_id),
                title: &artifact.title,
                kind: &artifact.kind,
                language: &artifact.language,
                content: &artifact.content,
            },
        )
        .await?;
        target.commit().await?;
        Ok(ImportedArtifactShareView {
            session: session_view(session),
            artifact: artifact_view(imported),
        })
    }

    async fn get_artifact_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<Option<SiteView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = sites::get_for_artifact(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(row.map(site_view))
    }

    async fn publish_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: PublishSiteInput<'_>,
    ) -> Result<SiteView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = sites::publish(
            &mut tx,
            sites::NewSite {
                space_id,
                artifact_id: input.artifact_id,
                created_by_user_id: Some(user_id),
                slug: input.slug,
                title: input.title,
                description: input.description,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(site_view(row))
    }

    async fn unpublish_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        sites::unpublish(&mut tx, space_id, artifact_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_sites(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SiteView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = sites::list_for_space(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(site_view).collect())
    }

    async fn public_site(&self, slug: &str) -> Result<Option<PublicSiteView>, StoreError> {
        Ok(self.store.lookup_site(slug).await?.map(public_site_view))
    }

    async fn remix_site(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        slug: &str,
    ) -> Result<ImportedArtifactShareView, StoreError> {
        let site = self
            .store
            .lookup_site(slug)
            .await?
            .ok_or_else(|| StoreError::not_found("site", slug))?;
        let mut target = self.begin(tenant_id).await?;
        let session = sessions::create(
            &mut target,
            sessions::NewSession {
                space_id,
                project_id: None,
                title: &site.title,
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user_id),
            },
        )
        .await?;
        let imported = artifacts::create(
            &mut target,
            artifacts::NewArtifact {
                space_id,
                session_id: session.id,
                run_id: None,
                message_id: None,
                user_id: Some(user_id),
                title: &site.title,
                kind: &site.kind,
                language: &site.language,
                content: &site.content,
            },
        )
        .await?;
        target.commit().await?;
        Ok(ImportedArtifactShareView {
            session: session_view(session),
            artifact: artifact_view(imported),
        })
    }

    async fn apply_artifact_edit(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        artifact_id: Uuid,
        user_id: UserId,
        edit: ArtifactCollabEdit,
    ) -> Result<ArtifactCollabResult, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let result = artifacts::apply_collaborative_edit(
            &mut tx,
            space_id,
            artifact_id,
            edit.base_version,
            artifacts::ArtifactPatch {
                title: edit.title.as_deref(),
                language: edit.language.as_deref(),
                content: edit.content.as_deref(),
                user_id: Some(user_id),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(ArtifactCollabResult {
            artifact: artifact_view(result.artifact),
            overlapping: result.overlapping,
        })
    }

    async fn synthesize_speech(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: Option<SessionId>,
        input: SpeechInput,
    ) -> Result<SpeechClip, SpeechError> {
        let resolved = self
            .speech_model(tenant_id, space_id, ModelRole::Speech)
            .await?;
        let model = resolved.reference.model().to_owned();
        let response = resolved
            .provider
            .synthesize_speech(ProviderSpeechRequest {
                model: model.clone(),
                input: input.input,
                voice: input.voice.clone(),
                format: input.format,
            })
            .await
            .map_err(|err| SpeechError::Provider(err.to_string()))?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
        let mut tx = self.begin(tenant_id).await?;
        media::create(
            &mut tx,
            media::NewGeneratedMedia {
                space_id,
                session_id,
                run_id: None,
                kind: "audio",
                mime: &response.mime,
                bytes: &response.bytes,
                token_hash: &token_hash,
                provider: Some(&resolved.provider_name),
                provider_id: None,
                model: Some(&model),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(SpeechClip {
            url: format!("/media/{token}"),
            mime: response.mime,
            model,
            voice: input.voice,
        })
    }

    async fn transcribe_audio(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: AudioTranscriptionInput,
    ) -> Result<String, SpeechError> {
        let resolved = self
            .speech_model(tenant_id, space_id, ModelRole::Transcription)
            .await?;
        resolved
            .provider
            .transcribe_audio(ProviderTranscriptionRequest {
                model: resolved.reference.model().to_owned(),
                filename: input.filename,
                mime: input.mime,
                bytes: input.bytes,
            })
            .await
            .map_err(|err| SpeechError::Provider(err.to_string()))
    }

    async fn list_generated_media(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: Option<SessionId>,
        limit: i64,
    ) -> Result<Vec<MediaItemView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = media::list_for_space(&mut tx, space_id, session_id, limit).await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
            if media::mint_token(&mut tx, space_id, row.id, &token_hash).await? {
                items.push(MediaItemView {
                    id: row.id,
                    kind: row.kind,
                    mime: row.mime,
                    byte_size: row.byte_size,
                    session_id: row.session_id,
                    run_id: row.run_id,
                    created_at: row.created_at,
                    url: format!("/media/{token}"),
                });
            }
        }
        tx.commit().await?;
        Ok(items)
    }

    async fn list_prompts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<PromptView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = prompts::list(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(prompt_view).collect())
    }

    async fn create_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        title: &str,
        body: &str,
    ) -> Result<PromptView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = prompts::create(&mut tx, space_id, user_id, title, body).await?;
        tx.commit().await?;
        Ok(prompt_view(row))
    }

    async fn update_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        prompt_id: Uuid,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<PromptView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = prompts::update(&mut tx, space_id, user_id, prompt_id, title, body).await?;
        tx.commit().await?;
        Ok(prompt_view(row))
    }

    async fn delete_prompt(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        prompt_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        prompts::delete(&mut tx, space_id, user_id, prompt_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn get_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = runs::get(&mut tx, run_id).await?;
        tx.commit().await?;

        Ok(run_view(row))
    }

    async fn run_tree(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<RunTreeNodeView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = runs::tree(&mut tx, run_id).await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|row| RunTreeNodeView {
                id: row.id,
                parent_run_id: row.parent_run_id,
                session_id: row.session_id,
                status: row.status,
                model: row.model,
                budget: row.budget,
                error: row.error,
                created_at: row.created_at,
                finished_at: row.finished_at,
            })
            .collect())
    }

    async fn list_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        from_seq: i64,
        limit: i64,
    ) -> Result<Vec<EventRow>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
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
        let mut tx = self.begin(tenant_id).await?;
        let rows = projects::list(&mut tx, Some(space_id), projects::MAX_LIST_LIMIT).await?;
        let mut views = Vec::with_capacity(rows.len());
        for row in rows {
            match project_view_for_actor(&mut tx, row).await {
                Ok(view) => views.push(view),
                Err(error) if error.is_not_found() => {}
                Err(error) => return Err(error),
            }
        }
        tx.commit().await?;

        Ok(views)
    }

    async fn create_project(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        new: NewProjectInput,
    ) -> Result<ProjectView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let actor = current_actor();
        let row = projects::create(
            &mut tx,
            projects::NewProject {
                space_id,
                name: &new.name,
                instructions: &new.instructions,
                default_model: new.default_model.as_deref(),
                repository_url: new.repository_url.as_deref(),
                visibility: &new.visibility,
                created_by_user_id: actor.map(|principal| principal.user_id),
            },
        )
        .await?;
        let view = project_view_for_actor(&mut tx, row).await?;
        tx.commit().await?;

        Ok(view)
    }

    async fn update_project(
        &self,
        tenant_id: TenantId,
        project_id: ProjectId,
        patch: ProjectPatch,
    ) -> Result<ProjectView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = projects::get(&mut tx, project_id).await?;
        let role = match current_actor() {
            Some(actor) if actor.tenant_id == existing.tenant_id => {
                projects::access_role(&mut tx, &existing, actor.user_id, actor.role).await?
            }
            _ => "owner".to_owned(),
        };
        if patch.visibility.is_some() && role != "owner" {
            return Err(StoreError::Conflict(
                "only the project owner can change visibility".to_owned(),
            ));
        }
        let row = projects::update(
            &mut tx,
            project_id,
            projects::ProjectUpdate {
                name: patch.name,
                instructions: patch.instructions,
                default_model: patch.default_model,
                repository_url: patch.repository_url,
                visibility: patch.visibility,
            },
        )
        .await?;
        let view = project_view_for_actor(&mut tx, row).await?;
        tx.commit().await?;

        Ok(view)
    }

    async fn delete_project(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let project = projects::get(&mut tx, project_id).await?;
        if project.space_id != space_id {
            return Err(StoreError::not_found("project", project_id));
        }
        ensure_deletions_allowed(&mut tx, project.space_id).await?;
        projects::delete(&mut tx, project_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn list_project_members(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectMemberView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let project = projects::get(&mut tx, project_id).await?;
        if project.space_id != space_id {
            return Err(StoreError::not_found("project", project_id));
        }
        let rows = project_members::list(&mut tx, space_id, project_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(project_member_view).collect())
    }

    async fn set_project_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
        role: &str,
    ) -> Result<ProjectMemberView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let project = projects::get(&mut tx, project_id).await?;
        if project.space_id != space_id {
            return Err(StoreError::not_found("project", project_id));
        }
        if let Some(actor) = current_actor()
            && actor.tenant_id == tenant_id
            && projects::access_role(&mut tx, &project, actor.user_id, actor.role).await? != "owner"
        {
            return Err(StoreError::Conflict(
                "only the project owner can manage collaborators".to_owned(),
            ));
        }
        let row = project_members::set_role(&mut tx, space_id, project_id, user_id, role).await?;
        tx.commit().await?;
        Ok(project_member_view(row))
    }

    async fn remove_project_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
        user_id: UserId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let project = projects::get(&mut tx, project_id).await?;
        if project.space_id != space_id {
            return Err(StoreError::not_found("project", project_id));
        }
        if let Some(actor) = current_actor()
            && actor.tenant_id == tenant_id
            && projects::access_role(&mut tx, &project, actor.user_id, actor.role).await? != "owner"
        {
            return Err(StoreError::Conflict(
                "only the project owner can manage collaborators".to_owned(),
            ));
        }
        project_members::remove(&mut tx, space_id, project_id, user_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn create_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        project_id: ProjectId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<ProjectShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = project_shares::create(
            &mut tx,
            project_shares::NewProjectShare {
                space_id,
                project_id,
                created_by_user_id: Some(user_id),
                token_hash,
                expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(project_share_view(row))
    }

    async fn list_project_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: ProjectId,
    ) -> Result<Vec<ProjectShareView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let project = projects::get(&mut tx, project_id).await?;
        if project.space_id != space_id {
            return Err(StoreError::not_found("project", project_id));
        }
        let rows = project_shares::list_for_project(&mut tx, space_id, project_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(project_share_view).collect())
    }

    async fn revoke_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<ProjectShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = project_shares::revoke(&mut tx, space_id, share_id).await?;
        tx.commit().await?;
        Ok(project_share_view(row))
    }

    async fn public_project_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicProjectShareView>, StoreError> {
        let Some(share) = self.store.lookup_project_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(share.tenant_id).await?;
        let snapshot =
            match project_shares::snapshot(&mut tx, share.space_id, share.project_id).await {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => return Ok(None),
                Err(error) => return Err(error),
            };
        tx.commit().await?;
        Ok(Some(PublicProjectShareView {
            id: share.id,
            name: snapshot.name,
            instructions: snapshot.instructions,
            default_model: snapshot.default_model,
            session_titles: snapshot.session_titles,
            file_names: snapshot.file_names,
            expires_at: share.expires_at,
            created_at: share.created_at,
        }))
    }

    async fn import_project_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        token_hash: &str,
    ) -> Result<ProjectView, StoreError> {
        let share = self
            .store
            .lookup_project_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("project_share", "token"))?;
        let mut source = self.store.begin_tenant(share.tenant_id).await?;
        let snapshot = project_shares::snapshot(&mut source, share.space_id, share.project_id)
            .await?
            .ok_or_else(|| StoreError::not_found("project_share", share.id))?;
        source.commit().await?;

        let mut target = self.begin(tenant_id).await?;
        let existing =
            projects::list(&mut target, Some(space_id), projects::MAX_LIST_LIMIT).await?;
        let base_name = snapshot.name.trim();
        let mut name = base_name.to_owned();
        let mut suffix = 1usize;
        while existing.iter().any(|project| project.name == name) {
            name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        let row = projects::create(
            &mut target,
            projects::NewProject {
                space_id,
                name: &name,
                instructions: &snapshot.instructions,
                default_model: snapshot.default_model.as_deref(),
                repository_url: None,
                visibility: "space",
                created_by_user_id: current_actor().map(|principal| principal.user_id),
            },
        )
        .await?;
        let view = project_view_for_actor(&mut target, row).await?;
        target.commit().await?;
        Ok(view)
    }

    async fn count_runs_between(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let runs = usage::count_runs(&mut tx, space_id, from, to).await?;
        tx.commit().await?;

        Ok(runs)
    }

    async fn count_user_runs_between(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<i64, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let runs = usage::count_runs_for_user(&mut tx, space_id, user_id, from, to).await?;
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
        let mut tx = self.begin(tenant_id).await?;
        let summary = usage::sum_by_space(&mut tx, space_id, from, to).await?;
        tx.commit().await?;

        Ok(UsageView {
            input_tokens: summary.input_tokens,
            output_tokens: summary.output_tokens,
            runs: summary.runs,
        })
    }

    async fn usage_breakdown(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<UsageBreakdownView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let breakdown = usage::breakdown(&mut tx, space_id, from, to).await?;
        tx.commit().await?;
        Ok(UsageBreakdownView {
            total: UsageView {
                input_tokens: breakdown.total.input_tokens,
                output_tokens: breakdown.total.output_tokens,
                runs: breakdown.total.runs,
            },
            by_model: breakdown
                .by_model
                .into_iter()
                .map(|slice| UsageModelView {
                    provider: slice.provider,
                    model: slice.model,
                    input_tokens: slice.input_tokens,
                    output_tokens: slice.output_tokens,
                    runs: slice.runs,
                })
                .collect(),
            by_day: breakdown
                .by_day
                .into_iter()
                .map(|slice| UsageDayView {
                    date: slice.date,
                    input_tokens: slice.input_tokens,
                    output_tokens: slice.output_tokens,
                    runs: slice.runs,
                })
                .collect(),
            by_member: breakdown
                .by_member
                .into_iter()
                .map(|slice| UsageMemberView {
                    user_id: slice.user_id,
                    display_name: slice.display_name,
                    email: slice.email,
                    input_tokens: slice.input_tokens,
                    output_tokens: slice.output_tokens,
                    runs: slice.runs,
                })
                .collect(),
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
        base_url: &str,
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

        let mut tx = self.begin(tenant_id).await?;
        let row = credentials::insert(
            &mut tx,
            credentials::NewCredential {
                space_id,
                provider,
                base_url,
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
        let mut tx = self.begin(tenant_id).await?;
        let rows = credentials::list_redacted(&mut tx, Some(space_id), credentials::MAX_LIST_LIMIT)
            .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(credential_view).collect())
    }

    async fn revoke_credential(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        credential_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        credentials::revoke(&mut tx, space_id, credential_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn update_credential(
        &self,
        tenant_id: TenantId,
        credential_id: Uuid,
        base_url: &str,
        label: &str,
        api_key: Option<&str>,
    ) -> Result<CredentialView, StoreError> {
        let encrypted = match api_key {
            Some(api_key) => {
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    StoreError::Conflict(
                        "BYOK is disabled: LANTING_MASTER_KEY is not set".to_owned(),
                    )
                })?;
                Some(
                    cipher
                        .encrypt(api_key.as_bytes())
                        .map_err(|err| StoreError::Conflict(err.to_string()))?,
                )
            }
            None => None,
        };
        let mut tx = self.begin(tenant_id).await?;
        let row = credentials::update(
            &mut tx,
            credential_id,
            credentials::CredentialUpdate {
                base_url,
                label,
                ciphertext: encrypted.as_ref().map(|value| value.0.as_slice()),
                nonce: encrypted.as_ref().map(|value| value.1.as_slice()),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(credential_view(row))
    }

    async fn list_model_configs(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<ModelConfigView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let space_ids =
            lanting_store::model_configs::effective_space_ids(&mut tx, space_id).await?;
        let mut rows =
            lanting_store::model_configs::list_team_for_spaces(&mut tx, &space_ids).await?;
        rows.extend(lanting_store::model_configs::list_personal(&mut tx, space_id, user_id).await?);
        rows.sort_by_key(|row| std::cmp::Reverse(row.updated_at));
        tx.commit().await?;
        Ok(rows.into_iter().map(model_config_view).collect())
    }

    async fn create_model_config(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewModelConfigInput,
    ) -> Result<ModelConfigView, StoreError> {
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            StoreError::Conflict(
                "model configuration storage is disabled: LANTING_MASTER_KEY is not set".to_owned(),
            )
        })?;
        let (ciphertext, nonce) = cipher
            .encrypt(input.token.as_bytes())
            .map_err(|err| StoreError::Crypto(err.to_string()))?;
        let models = serde_json::to_value(&input.models)?;
        let personal = input.scope == "personal";
        let mut tx = self.begin(tenant_id).await?;
        let row = lanting_store::model_configs::insert(
            &mut tx,
            lanting_store::model_configs::NewModelConfig {
                space_id,
                user_id: personal.then_some(user_id),
                scope: &input.scope,
                name: &input.name,
                provider: &input.provider,
                base_url: &input.base_url,
                ciphertext: &ciphertext,
                nonce: &nonce,
                models: &models,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(model_config_view(row))
    }

    async fn update_model_config(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        config_id: Uuid,
        input: ModelConfigPatchInput,
    ) -> Result<ModelConfigView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = lanting_store::model_configs::get(&mut tx, config_id).await?;
        let owns = existing.space_id == space_id
            && ((existing.scope == "team" && existing.user_id.is_none())
                || (existing.scope == "personal" && existing.user_id == Some(user_id)));
        if !owns {
            return Err(StoreError::not_found("model_config", config_id));
        }
        let sealed = match input
            .token
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(token) => {
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    StoreError::Conflict(
                        "model configuration storage is disabled: LANTING_MASTER_KEY is not set"
                            .to_owned(),
                    )
                })?;
                let (ciphertext, nonce) = cipher
                    .encrypt(token.as_bytes())
                    .map_err(|err| StoreError::Crypto(err.to_string()))?;
                Some((ciphertext, nonce))
            }
            None => None,
        };
        let models = serde_json::to_value(&input.models)?;
        let row = lanting_store::model_configs::update(
            &mut tx,
            config_id,
            lanting_store::model_configs::ModelConfigUpdate {
                name: &input.name,
                provider: &input.provider,
                base_url: &input.base_url,
                models: &models,
                ciphertext: sealed.as_ref().map(|(ciphertext, _)| ciphertext.as_slice()),
                nonce: sealed.as_ref().map(|(_, nonce)| nonce.as_slice()),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(model_config_view(row))
    }

    async fn delete_model_config(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        config_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = lanting_store::model_configs::get(&mut tx, config_id).await?;
        let owns = existing.space_id == space_id
            && ((existing.scope == "team" && existing.user_id.is_none())
                || (existing.scope == "personal" && existing.user_id == Some(user_id)));
        if !owns {
            return Err(StoreError::not_found("model_config", config_id));
        }
        lanting_store::model_configs::revoke(&mut tx, config_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn model_config_token(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        config_id: Uuid,
    ) -> Result<Option<String>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        if !lanting_store::model_configs::is_accessible(&mut tx, config_id, space_id, Some(user_id))
            .await?
        {
            return Err(StoreError::not_found("model_config", config_id));
        }
        let secret = lanting_store::model_configs::get_secret(&mut tx, config_id).await?;
        tx.commit().await?;
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            StoreError::Conflict(
                "model configuration storage is disabled: LANTING_MASTER_KEY is not set".to_owned(),
            )
        })?;
        let plaintext = cipher
            .decrypt(&secret.ciphertext, &secret.nonce)
            .map_err(|err| StoreError::Crypto(err.to_string()))?;
        Ok(Some(String::from_utf8(plaintext).map_err(|_| {
            StoreError::Crypto("decrypted model configuration token is not UTF-8".to_owned())
        })?))
    }

    async fn list_collections(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<CollectionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = collections::list(
            &mut tx,
            Some(space_id),
            project_id,
            collections::MAX_LIST_LIMIT,
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(collection_view).collect())
    }

    async fn create_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        project_id: Option<ProjectId>,
        name: &str,
    ) -> Result<CollectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = collections::create(
            &mut tx,
            collections::NewCollection {
                space_id,
                project_id,
                name,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(collection_view(row))
    }

    async fn rename_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: CollectionId,
        name: &str,
    ) -> Result<CollectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = collections::rename(&mut tx, space_id, collection_id, name).await?;
        tx.commit().await?;
        Ok(collection_view(row))
    }

    async fn delete_collection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: CollectionId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        collections::delete(&mut tx, space_id, collection_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn list_documents(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        collection_id: Option<CollectionId>,
        project_id: Option<ProjectId>,
    ) -> Result<Vec<DocumentView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = documents::list(
            &mut tx,
            Some(space_id),
            collection_id,
            project_id,
            documents::MAX_LIST_LIMIT,
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(document_view).collect())
    }

    async fn create_document(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        new: NewDocumentInput,
    ) -> Result<DocumentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = documents::create(
            &mut tx,
            documents::NewDocument {
                space_id,
                collection_id: new.collection_id,
                name: &new.name,
                mime: &new.mime,
                content: &new.content,
                object_key: new.object_key.as_deref(),
                byte_size: new.byte_size.unwrap_or(0),
            },
        )
        .await?;
        tx.commit().await?;

        Ok(document_view(row))
    }

    async fn delete_document(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        document_id: DocumentId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        documents::delete(&mut tx, space_id, document_id).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn list_user_files(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        kind: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<UserFileView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = user_files::list(&mut tx, space_id, user_id, kind, limit, offset).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(user_file_view).collect())
    }

    async fn get_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = user_files::get(&mut tx, space_id, user_id, id).await?;
        tx.commit().await?;
        Ok(user_file_view(row))
    }

    async fn create_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewUserFileInput,
    ) -> Result<UserFileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = user_files::create(
            &mut tx,
            user_files::NewUserFile {
                space_id,
                user_id,
                name: &input.name,
                mime: &input.mime,
                kind: &input.kind,
                byte_size: input.byte_size,
                object_key: &input.object_key,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(user_file_view(row))
    }

    async fn delete_user_file(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        id: UserFileId,
    ) -> Result<UserFileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        let row = user_files::delete(&mut tx, space_id, user_id, id).await?;
        tx.commit().await?;
        Ok(user_file_view(row))
    }

    async fn create_file_export(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: FileExportInput<'_>,
    ) -> Result<UserFileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        file_exports::create(
            &mut tx,
            file_exports::NewFileExport {
                space_id,
                file_id: input.file_id,
                created_by_user_id: input.user_id,
                token_hash: input.token_hash,
                expires_at: input.expires_at,
            },
        )
        .await?;
        let file = user_files::get(&mut tx, space_id, input.user_id, input.file_id).await?;
        tx.commit().await?;
        Ok(user_file_view(file))
    }

    async fn public_file_export(
        &self,
        token_hash: &str,
    ) -> Result<Option<FileExportDownloadView>, StoreError> {
        let Some(ticket) = self.store.lookup_file_export(token_hash).await? else {
            return Ok(None);
        };
        let Some(user_id) = ticket.created_by_user_id else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(ticket.tenant_id).await?;
        let file = match user_files::get(&mut tx, ticket.space_id, user_id, ticket.file_id).await {
            Ok(file) => file,
            Err(StoreError::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        tx.commit().await?;
        Ok(Some(FileExportDownloadView {
            file: user_file_view(file),
        }))
    }

    async fn list_computers(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ComputerView>, ComputerError> {
        let rows = self.computers.list(tenant_id, space_id).await?;
        Ok(rows.into_iter().map(computer_view).collect())
    }

    async fn create_computer(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        owner_user_id: UserId,
        input: CreateComputer,
    ) -> Result<ComputerView, ComputerError> {
        let row = self
            .computers
            .create(tenant_id, space_id, owner_user_id, input, Utc::now())
            .await?;
        Ok(computer_view(row))
    }

    async fn get_computer(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<ComputerView, ComputerError> {
        let row = self.computers.get(tenant_id, computer_id).await?;
        Ok(computer_view(row))
    }

    async fn delete_computer(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
    ) -> Result<(), ComputerError> {
        self.computers.delete(tenant_id, computer_id).await
    }

    async fn list_environment_profiles(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        include_all: bool,
    ) -> Result<Vec<EnvironmentProfileView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows =
            environment_profiles::list_visible(&mut tx, space_id, user_id, include_all).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(environment_profile_view).collect())
    }

    async fn get_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<EnvironmentProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = environment_profiles::get(&mut tx, space_id, id).await?;
        tx.commit().await?;
        Ok(environment_profile_view(row))
    }

    async fn create_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = environment_profiles::create(
            &mut tx,
            environment_profiles::NewEnvironmentProfile {
                space_id,
                name: &input.name,
                description: &input.description,
                image: &input.image,
                cpu_limit: input.cpu_limit,
                memory_mb: input.memory_mb,
                install_script: &input.install_script,
                start_script: &input.start_script,
                env_vars: &input.env_vars,
                required_secrets: &input.required_secrets,
                network_secrets: &input.network_secrets,
                vpn_secret: input.vpn_secret.as_deref(),
                allowed_hosts: &input.allowed_hosts,
                published: input.published,
                visibility: &input.visibility,
                created_by_user_id: user_id,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(environment_profile_view(row))
    }

    async fn update_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
        input: EnvironmentProfileInput,
    ) -> Result<EnvironmentProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = environment_profiles::update(
            &mut tx,
            space_id,
            id,
            environment_profiles::UpdateEnvironmentProfile {
                name: &input.name,
                description: &input.description,
                image: &input.image,
                cpu_limit: input.cpu_limit,
                memory_mb: input.memory_mb,
                install_script: &input.install_script,
                start_script: &input.start_script,
                env_vars: &input.env_vars,
                required_secrets: &input.required_secrets,
                network_secrets: &input.network_secrets,
                vpn_secret: input.vpn_secret.as_deref(),
                allowed_hosts: &input.allowed_hosts,
                published: input.published,
                visibility: &input.visibility,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(environment_profile_view(row))
    }

    async fn delete_environment_profile(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        environment_profiles::delete(&mut tx, space_id, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_environment_secrets(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<EnvironmentSecretView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = environment_secrets::list(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(environment_secret_view).collect())
    }

    async fn upsert_environment_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
        value: &str,
    ) -> Result<EnvironmentSecretView, StoreError> {
        let cipher = self
            .cipher
            .as_ref()
            .ok_or_else(|| StoreError::Crypto("LANTING_MASTER_KEY is not configured".to_owned()))?;
        let (ciphertext, nonce) = cipher
            .encrypt(value.as_bytes())
            .map_err(|err| StoreError::Crypto(err.to_string()))?;
        let mut tx = self.begin(tenant_id).await?;
        let row = environment_secrets::upsert(
            &mut tx,
            environment_secrets::NewEnvironmentSecret {
                space_id,
                user_id,
                name,
                ciphertext: &ciphertext,
                nonce: &nonce,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(environment_secret_view(row))
    }

    async fn delete_environment_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        environment_secrets::delete(&mut tx, space_id, user_id, name).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn resolve_environment_secrets(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut tx = self.begin(tenant_id).await?;
        let rows = environment_secrets::find_values(&mut tx, space_id, user_id, names).await?;
        tx.commit().await?;
        self.decrypt_environment_secrets(rows)
    }

    async fn resolve_computer_network_secrets(
        &self,
        tenant_id: TenantId,
        computer_id: ComputerId,
        names: &[String],
    ) -> Result<BTreeMap<String, String>, StoreError> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut tx = self.begin(tenant_id).await?;
        let computer = computers::get(&mut tx, computer_id).await?;
        if computer.state == lanting_store::ComputerState::Destroyed {
            return Err(StoreError::not_found("computer", computer_id));
        }
        let rows = environment_secrets::find_values(
            &mut tx,
            computer.space_id,
            computer.owner_user_id,
            names,
        )
        .await?;
        tx.commit().await?;
        self.decrypt_environment_secrets(rows)
    }

    async fn list_approvals(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<ApprovalView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = approvals::list_by_run(&mut tx, run_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(approval_view).collect())
    }

    async fn decide_approval(
        &self,
        tenant_id: TenantId,
        approval_id: ApprovalId,
        status: ApprovalStatus,
        decided_by: UserId,
    ) -> Result<ApprovalView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = approvals::decide(&mut tx, approval_id, status, decided_by).await?;
        tx.commit().await?;
        Ok(approval_view(row))
    }

    async fn search_knowledge(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        request: KnowledgeSearchRequest,
    ) -> Result<Vec<SearchHitView>, StoreError> {
        // Embed the query when a provider is configured. A failure is not
        // fatal: the fused statement degrades to its lexical half.
        let actor_user_id = current_actor()
            .filter(|actor| actor.tenant_id == tenant_id)
            .map(|actor| actor.user_id);
        let embedding = embed_text(
            &self.model_resolver,
            tenant_id,
            space_id,
            actor_user_id,
            &request.query,
        )
        .await;

        let mut tx = self.begin(tenant_id).await?;
        let hits = lanting_knowledge::hybrid_search(
            &mut tx,
            space_id,
            &request.query,
            embedding.as_deref(),
            request.collection_id,
            request.project_id,
            request.top_k,
        )
        .await?;
        tx.commit().await?;

        Ok(hits.into_iter().map(search_hit_view).collect())
    }

    async fn get_citation(
        &self,
        tenant_id: TenantId,
        chunk_id: ChunkId,
    ) -> Result<CitationView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = lanting_store::chunks::citation(&mut tx, chunk_id).await?;
        tx.commit().await?;
        Ok(citation_view(row))
    }

    async fn list_memories(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<MemoryView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = memories::list_for_user(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(memory_view).collect())
    }

    async fn create_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewMemoryInput,
    ) -> Result<MemoryView, StoreError> {
        let content = input.content;
        let embedding = embed_text(
            &self.model_resolver,
            tenant_id,
            space_id,
            Some(user_id),
            &content,
        )
        .await;
        let mut tx = self.begin(tenant_id).await?;
        let row = memories::create_with_embedding(
            &mut tx,
            memories::NewMemory {
                space_id,
                project_id: input.project_id,
                user_id: (input.scope == lanting_store::MemoryScope::User).then_some(user_id),
                scope: input.scope,
                content,
                pinned: input.pinned,
                source_session_id: None,
                source_message_id: None,
            },
            embedding.as_deref(),
        )
        .await?;
        tx.commit().await?;
        Ok(memory_view(row))
    }

    async fn update_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
        patch: MemoryPatch,
    ) -> Result<MemoryView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = memories::update(
            &mut tx,
            space_id,
            user_id,
            memory_id,
            patch.content.as_deref(),
            patch.pinned,
        )
        .await?;
        tx.commit().await?;
        Ok(memory_view(row))
    }

    async fn delete_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        memory_id: lanting_store::MemoryId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        memories::delete(&mut tx, space_id, user_id, memory_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_agents(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<AgentView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = agents::list_visible(&mut tx, space_id, user_id).await?;
        let credentials =
            agent_actions::list_agent_action_oauth(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(rows
            .into_iter()
            .map(|row| agent_view_with_oauth(row, &credentials))
            .collect())
    }

    async fn draft_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        description: &str,
        model: Option<&str>,
    ) -> Result<AgentDraftView, AgentDraftError> {
        let description = normalize_agent_description(description)?;
        let selector = normalize_agent_draft_model(model, &self.model)?;
        let provider = self
            .resolve_agent_draft_provider(tenant_id, space_id, &selector)
            .await?;
        draft_agent_with_provider(provider, &selector, &description).await
    }

    async fn create_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: NewAgentInput,
    ) -> Result<AgentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_agent_collections(&mut tx, space_id, &input.knowledge_collection_ids).await?;
        ensure_agent_mcp_servers(&mut tx, space_id, &input.mcp_server_ids).await?;
        let knowledge_collection_ids = input
            .knowledge_collection_ids
            .iter()
            .map(|id| id.into_inner())
            .collect::<Vec<_>>();
        let mcp_server_ids = input
            .mcp_server_ids
            .iter()
            .map(|id| id.into_inner())
            .collect::<Vec<_>>();
        let actions =
            seal_agent_actions(self.cipher.as_ref(), input.actions, &serde_json::json!([]))?;
        let row = agents::create(
            &mut tx,
            agents::NewAgent {
                space_id,
                role: &input.role,
                name: &input.name,
                description: &input.description,
                system_prompt: &input.system_prompt,
                model: &input.model,
                tools: &input.tools,
                skills: &input.skills,
                mcp_server_ids: &mcp_server_ids,
                budget: input.budget,
                conversation_starters: &input.conversation_starters,
                knowledge_collection_ids: &knowledge_collection_ids,
                actions: &actions,
                created_by_user_id: user_id,
                visibility: &input.visibility,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(agent_view(row))
    }

    async fn update_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        patch: AgentPatch,
    ) -> Result<AgentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = agents::get(&mut tx, agent_id).await?;
        if current.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id));
        }
        if current.visibility == "private" && current.created_by_user_id != Some(user_id) {
            return Err(StoreError::not_found("agent", agent_id));
        }
        if let Some(ids) = patch.knowledge_collection_ids.as_deref() {
            ensure_agent_collections(&mut tx, space_id, ids).await?;
        }
        if let Some(ids) = patch.mcp_server_ids.as_deref() {
            ensure_agent_mcp_servers(&mut tx, space_id, ids).await?;
        }
        let knowledge_collection_ids = patch
            .knowledge_collection_ids
            .as_ref()
            .map(|ids| ids.iter().map(|id| id.into_inner()).collect::<Vec<_>>());
        let mcp_server_ids = patch
            .mcp_server_ids
            .as_ref()
            .map(|ids| ids.iter().map(|id| id.into_inner()).collect::<Vec<_>>());
        let mut action_change = None;
        let actions = match patch.actions {
            Some(inputs) => {
                let before = current.actions.clone();
                let after = seal_agent_actions(self.cipher.as_ref(), inputs, &before)?;
                action_change = Some((before, after.clone()));
                Some(after)
            }
            None => None,
        };
        let row = agents::update(
            &mut tx,
            space_id,
            agent_id,
            agents::AgentUpdate {
                role: patch.role.as_deref(),
                name: patch.name.as_deref(),
                description: patch.description.as_deref(),
                system_prompt: patch.system_prompt.as_deref(),
                model: patch.model.as_deref(),
                tools: patch.tools.as_deref(),
                skills: patch.skills.as_deref(),
                mcp_server_ids: mcp_server_ids.as_deref(),
                budget: patch.budget,
                conversation_starters: patch.conversation_starters.as_deref(),
                knowledge_collection_ids: knowledge_collection_ids.as_deref(),
                actions,
                enabled: patch.enabled,
                visibility: patch.visibility.as_deref(),
            },
            user_id,
        )
        .await?;
        if let Some((before, after)) = action_change.as_ref() {
            agent_actions::reconcile_agent_action_oauth(&mut tx, agent_id, before, after).await?;
        }
        agent_store::sync_after_update(&mut tx, &row).await?;
        let credentials =
            agent_actions::list_agent_action_oauth_for_agent(&mut tx, agent_id, user_id).await?;
        tx.commit().await?;
        let credentials = credentials
            .into_iter()
            .map(|(name, value)| ((agent_id, name), value))
            .collect();
        Ok(agent_view_with_oauth(row, &credentials))
    }

    async fn list_agent_versions(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
    ) -> Result<Vec<AgentVersionView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id));
        }
        if agent.visibility == "private" && agent.created_by_user_id != Some(user_id) {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let rows = agents::list_versions(&mut tx, space_id, agent_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(agent_version_view).collect())
    }

    async fn restore_agent_version(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        version: i32,
    ) -> Result<AgentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id));
        }
        if agent.visibility == "private" && agent.created_by_user_id != Some(user_id) {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let snapshot = agents::get_version(&mut tx, agent_id, version).await?;
        if snapshot.space_id != space_id {
            return Err(StoreError::not_found("agent_version", version));
        }
        let before_actions = agent.actions;
        let valid_collections = existing_agent_collections(
            &mut tx,
            space_id,
            &snapshot
                .knowledge_collection_ids
                .iter()
                .copied()
                .map(CollectionId::new)
                .collect::<Vec<_>>(),
        )
        .await?;
        let valid_collection_ids = valid_collections
            .iter()
            .map(|id| id.into_inner())
            .collect::<Vec<_>>();
        let valid_mcp_servers = existing_agent_mcp_servers(
            &mut tx,
            space_id,
            &snapshot
                .mcp_server_ids
                .iter()
                .copied()
                .map(McpServerId::new)
                .collect::<Vec<_>>(),
        )
        .await?;
        let valid_mcp_server_ids = valid_mcp_servers
            .iter()
            .map(|id| id.into_inner())
            .collect::<Vec<_>>();
        let row = agents::update(
            &mut tx,
            space_id,
            agent_id,
            agents::AgentUpdate {
                role: Some(&snapshot.role),
                name: Some(&snapshot.name),
                description: Some(&snapshot.description),
                system_prompt: Some(&snapshot.system_prompt),
                model: Some(&snapshot.model),
                tools: Some(&snapshot.tools),
                skills: Some(&snapshot.skills),
                mcp_server_ids: Some(&valid_mcp_server_ids),
                budget: Some(snapshot.budget.clone()),
                conversation_starters: Some(&snapshot.conversation_starters),
                knowledge_collection_ids: Some(&valid_collection_ids),
                actions: Some(snapshot.actions.clone()),
                enabled: None,
                visibility: None,
            },
            user_id,
        )
        .await?;
        agent_actions::reconcile_agent_action_oauth(
            &mut tx,
            agent_id,
            &before_actions,
            &snapshot.actions,
        )
        .await?;
        agent_store::sync_after_update(&mut tx, &row).await?;
        let credentials =
            agent_actions::list_agent_action_oauth_for_agent(&mut tx, agent_id, user_id).await?;
        tx.commit().await?;
        let credentials = credentials
            .into_iter()
            .map(|(name, value)| ((agent_id, name), value))
            .collect();
        Ok(agent_view_with_oauth(row, &credentials))
    }

    async fn create_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        token_hash: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> Result<AgentShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id
            || (agent.visibility == "private" && agent.created_by_user_id != Some(user_id))
        {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let row = agent_shares::create(
            &mut tx,
            agent_shares::NewAgentShare {
                space_id,
                agent_id,
                created_by_user_id: Some(user_id),
                token_hash,
                expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(agent_share_view(row))
    }

    async fn list_agent_shares(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<Vec<AgentShareView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let rows = agent_shares::list_for_agent(&mut tx, space_id, agent_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(agent_share_view).collect())
    }

    async fn revoke_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        share_id: Uuid,
    ) -> Result<AgentShareView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = agent_shares::revoke(&mut tx, space_id, share_id).await?;
        tx.commit().await?;
        Ok(agent_share_view(row))
    }

    async fn public_agent_share(
        &self,
        token_hash: &str,
    ) -> Result<Option<PublicAgentShareView>, StoreError> {
        let Some(share) = self.store.lookup_agent_share(token_hash).await? else {
            return Ok(None);
        };
        let mut tx = self.store.begin_tenant(share.tenant_id).await?;
        let agent = match agents::get(&mut tx, share.agent_id).await {
            Ok(agent) => agent,
            Err(StoreError::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        tx.commit().await?;
        if agent.space_id != share.space_id {
            return Ok(None);
        }
        Ok(Some(PublicAgentShareView {
            id: share.id,
            name: agent.name,
            description: agent.description,
            conversation_starters: agent.conversation_starters,
            model: agent.model,
            tools: agent.tools,
            skills: agent.skills,
            actions: agent_action_names(&agent.actions),
            version: agent.version,
            expires_at: share.expires_at,
            created_at: share.created_at,
        }))
    }

    async fn install_agent_share(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        token_hash: &str,
    ) -> Result<AgentView, StoreError> {
        let share = self
            .store
            .lookup_agent_share(token_hash)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_share", "token"))?;
        let mut source = self.store.begin_tenant(share.tenant_id).await?;
        let source_agent = agents::get(&mut source, share.agent_id).await?;
        source.commit().await?;
        if source_agent.space_id != share.space_id {
            return Err(StoreError::not_found("agent_share", share.id));
        }

        let mut target = self.begin(tenant_id).await?;
        let existing = agents::list(&mut target, space_id).await?;
        let base_name = source_agent.name.trim();
        let mut name = base_name.to_owned();
        let mut suffix = 1usize;
        while existing.iter().any(|agent| agent.name == name) {
            name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        let actions = StoredAgentAction::list_to_value(
            &StoredAgentAction::parse_list(&source_agent.actions)
                .into_iter()
                .map(StoredAgentAction::without_secret)
                .collect::<Vec<_>>(),
        );
        let installed_model =
            if lanting_provider::parse_model_reference(&source_agent.model).is_some() {
                lanting_store::space_config::effective_space_settings(&mut target, space_id)
                    .await?
                    .default_model
                    .unwrap_or_default()
            } else {
                source_agent.model.clone()
            };
        let row = agents::create(
            &mut target,
            agents::NewAgent {
                space_id,
                role: &source_agent.role,
                name: &name,
                description: &source_agent.description,
                system_prompt: &source_agent.system_prompt,
                model: &installed_model,
                tools: &source_agent.tools,
                skills: &source_agent.skills,
                mcp_server_ids: &[],
                budget: Some(source_agent.budget.clone()),
                conversation_starters: &source_agent.conversation_starters,
                knowledge_collection_ids: &[],
                actions: &actions,
                created_by_user_id: user_id,
                visibility: "team",
            },
        )
        .await?;
        target.commit().await?;
        Ok(agent_view(row))
    }

    async fn delete_agent(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id
            || (agent.visibility == "private" && agent.created_by_user_id != Some(user_id))
        {
            return Err(StoreError::not_found("agent", agent_id));
        }
        agents::delete(&mut tx, space_id, agent_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn publish_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        category: &str,
        tags: &[String],
    ) -> Result<AgentStoreListingView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row =
            agent_store::publish(&mut tx, space_id, agent_id, user_id, category, tags).await?;
        tx.commit().await?;
        Ok(agent_store_listing_view(row, false, false, None))
    }

    async fn get_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<Option<AgentStoreListingView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = agent_store::get_for_agent(&mut tx, space_id, agent_id).await?;
        tx.commit().await?;
        Ok(row.map(|row| agent_store_listing_view(row, false, false, None)))
    }

    async fn unpublish_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = agent_store::unpublish(&mut tx, space_id, agent_id).await?;
        tx.commit().await?;
        Ok(agent_store_listing_view(row, false, false, None))
    }

    async fn list_agent_store(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        filter: AgentStoreFilter,
    ) -> Result<Vec<AgentStoreListingView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let installed = agent_store::installed_listing_ids(&mut tx, space_id).await?;
        let installed_versions = agent_store::installed_versions(&mut tx, space_id).await?;
        let favorites = agent_store::list_favorite_ids(&mut tx, user_id).await?;
        tx.commit().await?;
        let favorite_ids = filter
            .favorites_only
            .then(|| favorites.iter().copied().collect::<Vec<_>>());
        if filter.favorites_only && favorite_ids.as_ref().is_some_and(Vec::is_empty) {
            return Ok(Vec::new());
        }
        let sort = match filter.sort {
            AgentStoreSort::Popular => AgentListingSort::Popular,
            AgentStoreSort::Newest => AgentListingSort::Newest,
        };
        let rows = self
            .store
            .list_agent_listings(AgentListingFilter {
                tenant_id,
                query: &filter.query,
                category: filter.category.as_deref(),
                sort,
                limit: filter.limit,
                offset: filter.offset,
                favorite_ids: favorite_ids.as_deref(),
            })
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let is_installed = installed.contains(&row.id);
                let is_favorited = favorites.contains(&row.id);
                let installed_version = installed_versions.get(&row.id).copied();
                agent_store_listing_view(row, is_installed, is_favorited, installed_version)
            })
            .collect())
    }

    async fn get_public_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let row = self
            .store
            .get_internal_agent_listing(tenant_id, listing_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut tx = self.begin(tenant_id).await?;
        let installed = agent_store::installed_listing_ids(&mut tx, space_id).await?;
        let installed_versions = agent_store::installed_versions(&mut tx, space_id).await?;
        let favorites = agent_store::list_favorite_ids(&mut tx, user_id).await?;
        tx.commit().await?;
        let id = row.id;
        let installed_version = installed_versions.get(&id).copied();
        Ok(agent_store_listing_view(
            row,
            installed.contains(&id),
            favorites.contains(&id),
            installed_version,
        ))
    }

    async fn get_public_agent_store_listing_anonymous(
        &self,
        listing_id: AgentListingId,
    ) -> Result<AgentStoreListingView, StoreError> {
        let _ = listing_id;
        Err(StoreError::not_found("agent_listing", listing_id))
    }

    async fn install_agent_store_listing(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        let listing = self
            .store
            .get_internal_agent_listing(tenant_id, listing_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut source = self.begin(listing.tenant_id).await?;
        let source_agent = agents::get(&mut source, listing.agent_id).await?;
        source.commit().await?;
        if source_agent.space_id != listing.space_id {
            return Err(StoreError::not_found("agent_listing", listing_id));
        }
        if !source_agent.enabled {
            return Err(StoreError::Conflict(
                "this Agent Store listing is currently disabled".to_owned(),
            ));
        }

        let mut target = self.begin(tenant_id).await?;
        if let Some(existing) =
            agent_store::find_installed_agent(&mut target, space_id, listing_id).await?
        {
            target.commit().await?;
            return Ok(agent_view(existing));
        }
        let existing = agents::list(&mut target, space_id).await?;
        let base_name = source_agent.name.trim();
        let mut name = base_name.to_owned();
        let mut suffix = 1usize;
        while existing.iter().any(|agent| agent.name == name) {
            name = format!("{base_name} ({suffix})");
            suffix += 1;
        }
        let actions = StoredAgentAction::list_to_value(
            &StoredAgentAction::parse_list(&source_agent.actions)
                .into_iter()
                .map(StoredAgentAction::without_secret)
                .collect::<Vec<_>>(),
        );
        let installed_model =
            if lanting_provider::parse_model_reference(&source_agent.model).is_some() {
                lanting_store::space_config::effective_space_settings(&mut target, space_id)
                    .await?
                    .default_model
                    .unwrap_or_default()
            } else {
                source_agent.model.clone()
            };
        let row = agents::create(
            &mut target,
            agents::NewAgent {
                space_id,
                role: &source_agent.role,
                name: &name,
                description: &source_agent.description,
                system_prompt: &source_agent.system_prompt,
                model: &installed_model,
                tools: &source_agent.tools,
                skills: &source_agent.skills,
                mcp_server_ids: &[],
                budget: Some(source_agent.budget.clone()),
                conversation_starters: &source_agent.conversation_starters,
                knowledge_collection_ids: &[],
                actions: &actions,
                created_by_user_id: user_id,
                visibility: "team",
            },
        )
        .await?;
        agent_store::set_agent_catalog_listing(&mut target, row.id, Some(listing_id)).await?;
        agent_store::record_installation(&mut target, space_id, row.id, &listing, user_id).await?;
        agent_store::record_install(&mut target, listing_id).await?;
        target.commit().await?;
        Ok(agent_view(row))
    }

    async fn update_agent_store_installation(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        let listing = self
            .store
            .get_internal_agent_listing(tenant_id, listing_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut tx = self.begin(tenant_id).await?;
        let row = agent_store::update_installation(&mut tx, space_id, &listing, user_id).await?;
        tx.commit().await?;
        Ok(agent_view(row))
    }

    async fn preview_agent_store_installation_update(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        listing_id: AgentListingId,
    ) -> Result<agent_store::AgentUpdatePreview, StoreError> {
        let listing = self
            .store
            .get_internal_agent_listing(tenant_id, listing_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut tx = self.begin(tenant_id).await?;
        let preview = agent_store::preview_installation_update(&mut tx, space_id, &listing).await?;
        tx.commit().await?;
        Ok(preview)
    }

    async fn save_agent_store_update_copy(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        listing_id: AgentListingId,
    ) -> Result<AgentView, StoreError> {
        let listing = self
            .store
            .get_internal_agent_listing(tenant_id, listing_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", listing_id))?;
        let mut tx = self.begin(tenant_id).await?;
        let row = agent_store::save_update_copy(&mut tx, space_id, &listing, user_id).await?;
        tx.commit().await?;
        Ok(agent_view(row))
    }

    async fn set_agent_store_favorite(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        listing_id: AgentListingId,
        favorite: bool,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let state = agent_store::set_favorite(&mut tx, user_id, listing_id, favorite).await?;
        tx.commit().await?;
        Ok(state)
    }

    async fn get_agent_store_analytics(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        agent_id: AgentId,
        days: i64,
    ) -> Result<AgentStoreAnalyticsView, StoreError> {
        let days = days.clamp(1, 90);
        let mut tx = self.begin(tenant_id).await?;
        let listing = agent_store::get_for_agent(&mut tx, space_id, agent_id)
            .await?
            .ok_or_else(|| StoreError::not_found("agent_listing", agent_id))?;
        tx.commit().await?;
        let today = Utc::now().date_naive();
        let since = today - Duration::days(days - 1);
        let metrics = self
            .store
            .list_agent_listing_metrics(listing.id, since)
            .await?;
        let by_day = metrics
            .into_iter()
            .map(|row| (row.day, (row.installs, row.runs)))
            .collect::<HashMap<_, _>>();
        let daily = (0..days)
            .map(|offset| {
                let day = since + Duration::days(offset);
                let (installs, runs) = by_day.get(&day).copied().unwrap_or((0, 0));
                AgentStoreAnalyticsDayView {
                    day,
                    installs,
                    runs,
                }
            })
            .collect();
        Ok(AgentStoreAnalyticsView {
            listing_id: listing.id,
            installs_total: listing.install_count,
            runs_total: listing.run_count,
            days,
            daily,
        })
    }

    async fn start_agent_action_oauth(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
        redirect_uri: &str,
    ) -> Result<AgentActionOAuthStart, AgentActionOAuthError> {
        if self.cipher.is_none() {
            return Err(AgentActionOAuthError::Config(
                "LANTING_MASTER_KEY is required to store Agent Action OAuth tokens".to_owned(),
            ));
        }
        let mut tx = self.begin(tenant_id).await?;
        let agent = agents::get(&mut tx, agent_id).await?;
        if agent.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id).into());
        }
        let action = StoredAgentAction::parse_list(&agent.actions)
            .into_iter()
            .find(|action| action.name == action_name)
            .ok_or_else(|| StoreError::not_found("agent_action", action_name))?;
        if action.auth_type != AgentActionAuthType::OAuth {
            return Err(AgentActionOAuthError::Config(
                "this Agent Action is not configured for OAuth".to_owned(),
            ));
        }
        if action.oauth_token_exchange_method.as_deref() == Some("basic")
            && !action.has_oauth_client_secret()
        {
            return Err(AgentActionOAuthError::Config(
                "OAuth client secret is required for basic token exchange".to_owned(),
            ));
        }
        let metadata = agent_action_oauth_metadata(&action)?;
        let client_id = action.oauth_client_id.clone().ok_or_else(|| {
            AgentActionOAuthError::Config("OAuth client id is missing".to_owned())
        })?;
        let state = random_oauth_token();
        let verifier = random_oauth_token();
        let challenge = oauth::pkce_challenge(&verifier);
        let state_hash = hex::encode(Sha256::digest(state.as_bytes()));
        let expires_at = Utc::now() + Duration::minutes(10);
        self.store
            .create_agent_action_oauth_state(NewAgentActionOAuthState {
                state_hash: &state_hash,
                tenant_id,
                space_id,
                agent_id,
                action_name: &action.name,
                user_id,
                code_verifier: &verifier,
                redirect_uri,
                expires_at,
            })
            .await?;
        tx.commit().await?;
        let authorization_url = oauth::authorization_url(
            &metadata,
            &client_id,
            redirect_uri,
            &state,
            &challenge,
            &action.oauth_scopes,
        )?;
        Ok(AgentActionOAuthStart {
            authorization_url,
            expires_at,
        })
    }

    async fn complete_agent_action_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<AgentActionOAuthCompletion, AgentActionOAuthError> {
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            AgentActionOAuthError::Config(
                "LANTING_MASTER_KEY is required to store Agent Action OAuth tokens".to_owned(),
            )
        })?;
        let state_hash = hex::encode(Sha256::digest(state.as_bytes()));
        let pending = self
            .store
            .consume_agent_action_oauth_state(&state_hash)
            .await?
            .ok_or(AgentActionOAuthError::InvalidState)?;
        let mut tx = self.begin(pending.tenant_id).await?;
        let agent = agents::get(&mut tx, pending.agent_id).await?;
        if agent.space_id != pending.space_id {
            return Err(StoreError::not_found("agent", pending.agent_id).into());
        }
        let action = StoredAgentAction::parse_list(&agent.actions)
            .into_iter()
            .find(|action| action.name == pending.action_name)
            .ok_or_else(|| StoreError::not_found("agent_action", &pending.action_name))?;
        if action.auth_type != AgentActionAuthType::OAuth {
            return Err(AgentActionOAuthError::Config(
                "this Agent Action is not configured for OAuth".to_owned(),
            ));
        }
        let metadata = agent_action_oauth_metadata(&action)?;
        let client_id = action.oauth_client_id.clone().ok_or_else(|| {
            AgentActionOAuthError::Config("OAuth client id is missing".to_owned())
        })?;
        let client_secret = match (
            action.oauth_client_secret_ciphertext.as_deref(),
            action.oauth_client_secret_nonce.as_deref(),
        ) {
            (Some(ciphertext), Some(nonce)) => {
                Some(decrypt_agent_action_oauth_field(cipher, ciphertext, nonce)?)
            }
            _ => None,
        };
        if action.oauth_token_exchange_method.as_deref() == Some("basic") && client_secret.is_none()
        {
            return Err(AgentActionOAuthError::Config(
                "OAuth client secret is required for basic token exchange".to_owned(),
            ));
        }
        let token = oauth::exchange_code(
            &metadata,
            &client_id,
            client_secret.as_deref(),
            agent_action_oauth_token_method(&action),
            code,
            &pending.redirect_uri,
            &pending.code_verifier,
        )
        .await?;
        let existing = agent_actions::get_agent_action_oauth(
            &mut tx,
            pending.agent_id,
            &pending.action_name,
            pending.user_id,
        )
        .await?;
        let mut user_oauth = existing
            .as_ref()
            .map(StoredOAuth::from_value)
            .unwrap_or_default();
        apply_oauth_token(cipher, &mut user_oauth, token)
            .map_err(|err| AgentActionOAuthError::Config(err.to_string()))?;
        let connected_at = Utc::now();
        user_oauth.connected_at = Some(connected_at.timestamp());
        agent_actions::set_agent_action_oauth(
            &mut tx,
            pending.agent_id,
            &pending.action_name,
            pending.user_id,
            &user_oauth.tokens_only().to_value(),
        )
        .await?;
        tx.commit().await?;
        Ok(AgentActionOAuthCompletion {
            agent_id: pending.agent_id,
            action_name: pending.action_name,
            name: agent.name,
            connected_at,
        })
    }

    async fn disconnect_agent_action_oauth(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        agent_id: AgentId,
        action_name: &str,
    ) -> Result<AgentView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = agents::get(&mut tx, agent_id).await?;
        if row.space_id != space_id {
            return Err(StoreError::not_found("agent", agent_id));
        }
        let action = StoredAgentAction::parse_list(&row.actions)
            .into_iter()
            .find(|action| action.name == action_name)
            .ok_or_else(|| StoreError::not_found("agent_action", action_name))?;
        if action.auth_type != AgentActionAuthType::OAuth {
            return Err(StoreError::Conflict(
                "this Agent Action is not configured for OAuth".to_owned(),
            ));
        }
        agent_actions::delete_agent_action_oauth(&mut tx, agent_id, action_name, user_id).await?;
        let credentials =
            agent_actions::list_agent_action_oauth_for_agent(&mut tx, agent_id, user_id).await?;
        let credentials = credentials
            .into_iter()
            .map(|(name, value)| ((agent_id, name), value))
            .collect();
        let view = agent_view_with_oauth(row, &credentials);
        tx.commit().await?;
        Ok(view)
    }

    async fn list_mcp_servers(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<Vec<McpServerView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = integrations::list_mcp_servers(&mut tx, space_id).await?;
        let accounts =
            integrations::list_mcp_user_oauth_accounts(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        let mut by_server: HashMap<McpServerId, Vec<lanting_store::McpUserOAuthAccountRow>> =
            HashMap::new();
        for account in accounts {
            by_server
                .entry(account.mcp_server_id)
                .or_default()
                .push(account);
        }
        Ok(rows
            .into_iter()
            .map(|row| {
                let accounts = by_server.get(&row.id).map(Vec::as_slice).unwrap_or(&[]);
                mcp_server_view(row, accounts)
            })
            .collect())
    }

    async fn create_mcp_server(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: NewMcpServerInput,
    ) -> Result<McpServerView, StoreError> {
        if input.oauth_enabled && input.transport != "http" {
            return Err(StoreError::Conflict(
                "OAuth is only supported for HTTP MCP servers".to_owned(),
            ));
        }
        let sealed = match input.bearer.filter(|token| !token.trim().is_empty()) {
            Some(token) => {
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    StoreError::Conflict(
                        "LANTING_MASTER_KEY is required to store MCP bearer tokens".to_owned(),
                    )
                })?;
                let (ciphertext, nonce) = cipher
                    .encrypt(token.as_bytes())
                    .map_err(|err| StoreError::Conflict(err.to_string()))?;
                Some((ciphertext, nonce))
            }
            None => None,
        };
        let oauth = StoredOAuth {
            enabled: input.oauth_enabled,
            client_id: input.oauth_client_id,
            ..StoredOAuth::default()
        }
        .to_value();
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::create_mcp_server(
            &mut tx,
            integrations::NewMcpServer {
                space_id,
                name: &input.name,
                transport: &input.transport,
                endpoint: input.endpoint.as_deref(),
                command: input.command.as_deref(),
                args: input.args,
                bearer_ciphertext: sealed.as_ref().map(|(value, _)| value.as_slice()),
                bearer_nonce: sealed.as_ref().map(|(_, value)| value.as_slice()),
                oauth: &oauth,
                allowed_tools: &input.allowed_tools,
                approval_policy: &input.approval_policy,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(mcp_server_view(row, &[]))
    }

    async fn update_mcp_server(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        patch: McpServerPatchInput,
    ) -> Result<McpServerView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::update_mcp_server(
            &mut tx,
            id,
            integrations::McpServerPatch {
                endpoint: patch.endpoint,
                command: patch.command,
                args: patch.args,
                allowed_tools: patch.allowed_tools,
                approval_policy: patch.approval_policy,
                enabled: patch.enabled,
                oauth_enabled: patch.oauth_enabled,
            },
        )
        .await?;
        let accounts =
            integrations::list_mcp_user_oauth_accounts_for_server(&mut tx, id, user_id).await?;
        tx.commit().await?;
        Ok(mcp_server_view(row, &accounts))
    }

    async fn delete_mcp_server(
        &self,
        tenant_id: TenantId,
        id: McpServerId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        integrations::delete_mcp_server(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn call_mcp_app_tool(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        name: &str,
        arguments: serde_json::Value,
        approved: bool,
    ) -> Result<serde_json::Value, McpAppCallError> {
        let (server_name, tool_name) = parse_mcp_app_tool_name(name)?;
        let mut tx = self.begin(tenant_id).await?;
        let servers = integrations::worker_mcp_servers(&mut tx, space_id).await?;
        let server = servers
            .into_iter()
            .find(|server| server.row.name == server_name)
            .ok_or_else(|| McpAppCallError::NotFound(server_name.to_owned()))?;
        if !server.row.allowed_tools.is_empty()
            && !server
                .row
                .allowed_tools
                .iter()
                .any(|tool| tool == tool_name)
        {
            return Err(McpAppCallError::NotAllowed(tool_name.to_owned()));
        }
        match server.row.approval_policy.as_str() {
            "auto" => {}
            "deny" => return Err(McpAppCallError::NotAllowed(tool_name.to_owned())),
            _ if approved => {}
            _ => return Err(McpAppCallError::ApprovalRequired(tool_name.to_owned())),
        }
        let metadata = StoredOAuth::from_value(&server.oauth);
        let user_account = if metadata.enabled {
            integrations::get_default_mcp_user_oauth_account(&mut tx, server.row.id, user_id)
                .await?
        } else {
            None
        };
        tx.commit().await?;
        let bearer =
            if metadata.enabled {
                let account = user_account
                    .ok_or_else(|| McpAppCallError::OAuthRequired(server.row.name.clone()))?;
                Some(
                    self.resolve_mcp_app_oauth_token(
                        tenant_id,
                        server.row.id,
                        user_id,
                        account.id,
                        &metadata,
                        &account.oauth,
                    )
                    .await?,
                )
            } else if server.row.has_bearer {
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    McpAppCallError::Credential(
                        "LANTING_MASTER_KEY is unavailable for MCP bearer decryption".to_owned(),
                    )
                })?;
                let ciphertext = server.bearer_ciphertext.as_deref().ok_or_else(|| {
                    McpAppCallError::Credential("MCP bearer ciphertext is missing".to_owned())
                })?;
                let nonce = server.bearer_nonce.as_deref().ok_or_else(|| {
                    McpAppCallError::Credential("MCP bearer nonce is missing".to_owned())
                })?;
                let plaintext = cipher
                    .decrypt(ciphertext, nonce)
                    .map_err(|err| McpAppCallError::Credential(err.to_string()))?;
                Some(String::from_utf8(plaintext).map_err(|_| {
                    McpAppCallError::Credential("MCP bearer is not UTF-8".to_owned())
                })?)
            } else {
                None
            };
        let client: Arc<dyn McpClient> = if server.row.transport == "http" {
            let endpoint = server.row.endpoint.ok_or_else(|| {
                McpAppCallError::Protocol("MCP HTTP endpoint is missing".to_owned())
            })?;
            Arc::new(HttpMcpClient::new(endpoint, bearer))
        } else {
            let command = server.row.command.ok_or_else(|| {
                McpAppCallError::Protocol("MCP stdio command is missing".to_owned())
            })?;
            let args = server
                .row
                .args
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            Arc::new(
                StdioMcpClient::spawn(&command, &args)
                    .map_err(|err| McpAppCallError::Protocol(err.to_string()))?,
            )
        };
        client
            .request(
                "tools/call",
                serde_json::json!({"name": tool_name, "arguments": arguments}),
            )
            .await
            .map_err(|err| McpAppCallError::Protocol(err.to_string()))
    }

    async fn start_mcp_oauth(
        &self,
        input: McpOAuthStartInput<'_>,
    ) -> Result<McpOAuthStart, McpOAuthError> {
        let McpOAuthStartInput {
            tenant_id,
            space_id,
            user_id,
            server_id: id,
            redirect_uri,
            label,
            account_hint,
        } = input;
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            McpOAuthError::Config(
                "LANTING_MASTER_KEY is required to store MCP OAuth tokens".to_owned(),
            )
        })?;
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::get_mcp_server(&mut tx, id).await?;
        if row.space_id != space_id {
            return Err(StoreError::not_found("mcp_server", id).into());
        }
        let endpoint = row
            .endpoint
            .clone()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| McpOAuthError::Config("MCP server has no HTTP endpoint".to_owned()))?;
        if row.transport != "http" {
            return Err(McpOAuthError::Config(
                "OAuth is only supported for HTTP MCP servers".to_owned(),
            ));
        }
        let mut stored = StoredOAuth::from_value(&row.oauth);
        stored.clear_tokens();
        if !stored.enabled {
            return Err(McpOAuthError::Config(
                "OAuth is not enabled for this MCP server".to_owned(),
            ));
        }
        if stored.authorization_endpoint.is_none()
            || stored.token_endpoint.is_none()
            || stored.client_id.is_none()
        {
            let discovered =
                oauth::discover_and_register(&endpoint, redirect_uri, stored.client_id.as_deref())
                    .await?;
            stored.authorization_endpoint = Some(discovered.metadata.authorization_endpoint);
            stored.token_endpoint = Some(discovered.metadata.token_endpoint);
            stored.registration_endpoint = discovered.metadata.registration_endpoint;
            if stored.scopes.is_empty() {
                stored.scopes = discovered.scopes;
            }
            stored.client_id = Some(discovered.client_id);
            stored.token_endpoint_auth_method = discovered.token_endpoint_auth_method;
            if let Some(secret) = discovered.client_secret {
                let (ciphertext, nonce) = encrypt_oauth_field(cipher, secret.as_bytes())?;
                stored.client_secret_ciphertext = Some(ciphertext);
                stored.client_secret_nonce = Some(nonce);
            }
            integrations::set_mcp_oauth(&mut tx, id, &stored.to_value()).await?;
        }
        let metadata = stored_oauth_metadata(&stored)?;
        let client_id = stored
            .client_id
            .clone()
            .ok_or_else(|| McpOAuthError::Config("OAuth client id is missing".to_owned()))?;
        let state = random_oauth_token();
        let verifier = random_oauth_token();
        let challenge = oauth::pkce_challenge(&verifier);
        let state_hash = hex::encode(Sha256::digest(state.as_bytes()));
        let expires_at = Utc::now() + Duration::minutes(10);
        let requested_label = label.map(str::trim).filter(|value| !value.is_empty());
        if requested_label.is_some_and(|value| value.chars().count() > 80) {
            return Err(McpOAuthError::Config(
                "MCP account label must be at most 80 characters".to_owned(),
            ));
        }
        let hint = account_hint
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("");
        if hint.chars().count() > 200 {
            return Err(McpOAuthError::Config(
                "MCP account hint must be at most 200 characters".to_owned(),
            ));
        }
        let connection_id = Uuid::new_v4();
        let count = integrations::count_mcp_user_oauth_accounts(&mut tx, id, user_id).await?;
        let connection_label = match requested_label {
            Some(value) => value.to_owned(),
            None if count == 0 => "默认账号".to_owned(),
            None => {
                let mut index = count + 1;
                loop {
                    let candidate = format!("账号 {index}");
                    if !integrations::mcp_user_oauth_label_exists(&mut tx, id, user_id, &candidate)
                        .await?
                    {
                        break candidate;
                    }
                    index += 1;
                }
            }
        };
        if integrations::mcp_user_oauth_label_exists(&mut tx, id, user_id, &connection_label)
            .await?
        {
            return Err(McpOAuthError::Config(
                "an MCP account with this label already exists".to_owned(),
            ));
        }
        self.store
            .create_mcp_oauth_state(integrations::NewMcpOAuthState {
                state_hash: &state_hash,
                tenant_id,
                space_id,
                mcp_server_id: id,
                user_id,
                connection_id,
                connection_label: Some(&connection_label),
                account_hint: (!hint.is_empty()).then_some(hint),
                code_verifier: &verifier,
                redirect_uri,
                expires_at,
            })
            .await?;
        tx.commit().await?;
        let authorization_url = oauth::authorization_url(
            &metadata,
            &client_id,
            redirect_uri,
            &state,
            &challenge,
            &stored.scopes,
        )?;
        Ok(McpOAuthStart {
            authorization_url,
            expires_at,
        })
    }

    async fn complete_mcp_oauth(
        &self,
        code: &str,
        state: &str,
    ) -> Result<McpOAuthCompletion, McpOAuthError> {
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            McpOAuthError::Config(
                "LANTING_MASTER_KEY is required to store MCP OAuth tokens".to_owned(),
            )
        })?;
        let state_hash = hex::encode(Sha256::digest(state.as_bytes()));
        let pending = self
            .store
            .consume_mcp_oauth_state(&state_hash)
            .await?
            .ok_or(McpOAuthError::InvalidState)?;
        let mut tx = self.begin(pending.tenant_id).await?;
        let row = integrations::get_mcp_server(&mut tx, pending.mcp_server_id).await?;
        if row.space_id != pending.space_id {
            return Err(StoreError::not_found("mcp_server", row.id).into());
        }
        let mut stored = StoredOAuth::from_value(&row.oauth);
        stored.clear_tokens();
        let metadata = stored_oauth_metadata(&stored)?;
        let client_id = stored
            .client_id
            .clone()
            .ok_or_else(|| McpOAuthError::Config("OAuth client id is missing".to_owned()))?;
        let client_secret = match (
            stored.client_secret_ciphertext.as_deref(),
            stored.client_secret_nonce.as_deref(),
        ) {
            (Some(ciphertext), Some(nonce)) => {
                Some(decrypt_oauth_field(cipher, ciphertext, nonce)?)
            }
            _ => None,
        };
        let token = oauth::exchange_code(
            &metadata,
            &client_id,
            client_secret.as_deref(),
            stored.token_endpoint_auth_method.as_deref(),
            code,
            &pending.redirect_uri,
            &pending.code_verifier,
        )
        .await?;
        let existing = integrations::get_mcp_user_oauth_account(
            &mut tx,
            row.id,
            pending.user_id,
            pending.connection_id,
        )
        .await?;
        let mut user_oauth = existing
            .as_ref()
            .map(|account| StoredOAuth::from_value(&account.oauth))
            .unwrap_or_default();
        apply_oauth_token(cipher, &mut user_oauth, token)?;
        let connected_at = Utc::now();
        user_oauth.connected_at = Some(connected_at.timestamp());
        let connection_label = pending
            .connection_label
            .clone()
            .or_else(|| existing.as_ref().map(|account| account.label.clone()))
            .unwrap_or_else(|| {
                if existing.is_some() {
                    "默认账号".to_owned()
                } else {
                    "新账号".to_owned()
                }
            });
        let account_hint = pending
            .account_hint
            .clone()
            .or_else(|| {
                existing
                    .as_ref()
                    .map(|account| account.account_hint.clone())
            })
            .unwrap_or_default();
        integrations::upsert_mcp_user_oauth_account(
            &mut tx,
            integrations::NewMcpUserOAuthAccount {
                id: pending.connection_id,
                mcp_server_id: row.id,
                user_id: pending.user_id,
                label: &connection_label,
                account_hint: &account_hint,
                oauth: &user_oauth.tokens_only().to_value(),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(McpOAuthCompletion {
            server_id: row.id,
            name: row.name,
            connection_id: pending.connection_id,
            connection_label,
            connected_at,
        })
    }

    async fn disconnect_mcp_oauth(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
    ) -> Result<McpServerView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::get_mcp_server(&mut tx, id).await?;
        integrations::delete_mcp_user_oauth(&mut tx, id, user_id).await?;
        tx.commit().await?;
        Ok(mcp_server_view(row, &[]))
    }

    async fn set_default_mcp_oauth_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::get_mcp_server(&mut tx, id).await?;
        integrations::set_default_mcp_user_oauth_account(&mut tx, id, user_id, connection_id)
            .await?;
        let accounts =
            integrations::list_mcp_user_oauth_accounts_for_server(&mut tx, id, user_id).await?;
        tx.commit().await?;
        Ok(mcp_server_view(row, &accounts))
    }

    async fn disconnect_mcp_oauth_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        id: McpServerId,
        connection_id: Uuid,
    ) -> Result<McpServerView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::get_mcp_server(&mut tx, id).await?;
        integrations::delete_mcp_user_oauth_account(&mut tx, id, user_id, connection_id).await?;
        let accounts =
            integrations::list_mcp_user_oauth_accounts_for_server(&mut tx, id, user_id).await?;
        tx.commit().await?;
        Ok(mcp_server_view(row, &accounts))
    }

    async fn get_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = github_connections::get(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(row
            .map(GitHubConnectionView::from_row)
            .unwrap_or_else(GitHubConnectionView::disconnected))
    }

    async fn connect_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitHubConnectionView, GitHubConnectionError> {
        let token = token.trim();
        let base_url = match base_url.map(str::trim).filter(|value| !value.is_empty()) {
            Some(raw) => normalize_github_base_url(raw)?,
            None => self.github_api_url.clone(),
        };
        let profile = fetch_github_profile(&base_url, token).await?;
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            GitHubConnectionError::Config(
                "LANTING_MASTER_KEY is required to store GitHub tokens".to_owned(),
            )
        })?;
        let (ciphertext, nonce) = cipher
            .encrypt(token.as_bytes())
            .map_err(|err| GitHubConnectionError::Config(err.to_string()))?;
        let mut tx = self.begin(tenant_id).await?;
        let row = github_connections::upsert(
            &mut tx,
            github_connections::NewGitHubConnection {
                space_id,
                user_id,
                login: &profile.login,
                display_name: &profile.display_name,
                avatar_url: &profile.avatar_url,
                base_url: &base_url,
                ciphertext: &ciphertext,
                nonce: &nonce,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(GitHubConnectionView::from_row(row))
    }

    async fn disconnect_github_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitHubConnectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        github_connections::delete(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(GitHubConnectionView::disconnected())
    }

    async fn get_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = gitlab_connections::get(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(row
            .map(GitLabConnectionView::from_row)
            .unwrap_or_else(GitLabConnectionView::disconnected))
    }

    async fn connect_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        base_url: Option<&str>,
        token: &str,
    ) -> Result<GitLabConnectionView, GitLabConnectionError> {
        let token = token.trim();
        let base_url = match base_url.map(str::trim).filter(|value| !value.is_empty()) {
            Some(raw) => normalize_gitlab_base_url(raw)?,
            None => self.gitlab_api_url.clone(),
        };
        let profile = fetch_gitlab_profile(&base_url, token).await?;
        let cipher = self.cipher.as_ref().ok_or_else(|| {
            GitLabConnectionError::Config(
                "LANTING_MASTER_KEY is required to store GitLab tokens".to_owned(),
            )
        })?;
        let (ciphertext, nonce) = cipher
            .encrypt(token.as_bytes())
            .map_err(|err| GitLabConnectionError::Config(err.to_string()))?;
        let mut tx = self.begin(tenant_id).await?;
        let row = gitlab_connections::upsert(
            &mut tx,
            gitlab_connections::NewGitLabConnection {
                space_id,
                user_id,
                login: &profile.login,
                display_name: &profile.display_name,
                avatar_url: &profile.avatar_url,
                base_url: &base_url,
                ciphertext: &ciphertext,
                nonce: &nonce,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(GitLabConnectionView::from_row(row))
    }

    async fn disconnect_gitlab_connection(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<GitLabConnectionView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        gitlab_connections::delete(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(GitLabConnectionView::disconnected())
    }

    async fn list_agent_hooks(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<AgentHookView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = hooks::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(agent_hook_view).collect())
    }

    async fn create_agent_hook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = hooks::create(
            &mut tx,
            hooks::NewAgentHook {
                space_id,
                name: &input.name,
                event: &input.event,
                matcher: &input.matcher,
                handler_type: &input.handler_type,
                server_name: input.server_name.as_deref(),
                tool_name: input.tool_name.as_deref(),
                command: input.command.as_deref(),
                input_template: &input.input_template,
                timeout_secs: input.timeout_secs,
                enabled: input.enabled,
                created_by_user_id: user_id,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(agent_hook_view(row))
    }

    async fn update_agent_hook(
        &self,
        tenant_id: TenantId,
        id: Uuid,
        input: AgentHookInput,
    ) -> Result<AgentHookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = hooks::update(
            &mut tx,
            id,
            hooks::UpdateAgentHook {
                name: &input.name,
                event: &input.event,
                matcher: &input.matcher,
                handler_type: &input.handler_type,
                server_name: input.server_name.as_deref(),
                tool_name: input.tool_name.as_deref(),
                command: input.command.as_deref(),
                input_template: &input.input_template,
                timeout_secs: input.timeout_secs,
                enabled: input.enabled,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(agent_hook_view(row))
    }

    async fn delete_agent_hook(&self, tenant_id: TenantId, id: Uuid) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        hooks::delete(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_skills(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<SkillView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = integrations::list_skills(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(skill_view).collect())
    }

    async fn import_skills(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        inputs: Vec<NewSkillInput>,
    ) -> Result<Vec<SkillView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let mut rows = Vec::with_capacity(inputs.len());
        for input in inputs {
            let row = integrations::create_skill(
                &mut tx,
                integrations::NewSkill {
                    space_id,
                    name: &input.name,
                    description: &input.description,
                    version: &input.version,
                    body: &input.body,
                    scripts: &input.scripts,
                    assets: &input.assets,
                    source_url: input.source_url.as_deref(),
                },
            )
            .await?;
            rows.push(skill_view(row));
        }
        tx.commit().await?;
        Ok(rows)
    }

    async fn update_skill(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: SkillId,
        patch: SkillPatchInput,
    ) -> Result<SkillView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::update_skill(
            &mut tx,
            space_id,
            id,
            integrations::SkillPatch {
                name: patch.name,
                description: patch.description,
                version: patch.version,
                body: patch.body,
                enabled: patch.enabled,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(skill_view(row))
    }

    async fn delete_skill(&self, tenant_id: TenantId, id: SkillId) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        integrations::delete_skill(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn get_space_settings(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<SpaceSettingsView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = integrations::get_space_settings(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(space_settings_view(row))
    }

    async fn get_space_ip_allowlist(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<String>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let allowed = integrations::get_space_settings(&mut tx, space_id)
            .await?
            .allowed_ip_cidrs;
        tx.commit().await?;
        Ok(allowed)
    }

    async fn update_space_settings(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        allowed_models: Option<Vec<String>>,
        allowed_ip_cidrs: Option<Vec<String>>,
        retention_days: Option<Option<i32>>,
        run_quota_per_day: Option<Option<i32>>,
        member_run_quota_per_day: Option<Option<i32>>,
        legal_hold: Option<bool>,
        legal_hold_reason: Option<&str>,
        default_model: Option<Option<String>>,
        workspace_instructions: Option<&str>,
    ) -> Result<SpaceSettingsView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let effective = integrations::get_space_settings(&mut tx, space_id).await?;
        let mut row = integrations::get_own_space_settings(&mut tx, space_id).await?;
        let effective_allowed = allowed_models
            .as_deref()
            .unwrap_or(effective.allowed_models.as_slice());
        if let Some(model) = default_model.as_ref().and_then(|value| value.as_deref())
            && !model_is_allowed(effective_allowed, model)
        {
            return Err(StoreError::Conflict(format!(
                "default_model_not_allowed: default model {model} is not allowed in this space"
            )));
        }
        if let Some(allowed_models) = allowed_models {
            row = integrations::update_allowed_models(&mut tx, space_id, &allowed_models).await?;
        }
        let row = match allowed_ip_cidrs {
            Some(allowed_ip_cidrs) => {
                integrations::update_ip_allowlist(&mut tx, space_id, &allowed_ip_cidrs).await?
            }
            None => row,
        };
        let row = match retention_days {
            Some(retention_days) => {
                integrations::update_retention_days(&mut tx, space_id, retention_days).await?
            }
            None => row,
        };
        let row = match run_quota_per_day {
            Some(run_quota_per_day) => {
                integrations::update_run_quota(&mut tx, space_id, run_quota_per_day).await?
            }
            None => row,
        };
        let row = match member_run_quota_per_day {
            Some(member_run_quota_per_day) => {
                integrations::update_member_run_quota(&mut tx, space_id, member_run_quota_per_day)
                    .await?
            }
            None => row,
        };
        let _ = match legal_hold {
            Some(enabled) => {
                let reason = legal_hold_reason
                    .unwrap_or(&row.legal_hold_reason)
                    .to_owned();
                if row.legal_hold_enabled == enabled
                    && (!enabled || row.legal_hold_reason == reason)
                {
                    row
                } else {
                    integrations::update_legal_hold(&mut tx, space_id, enabled, &reason).await?
                }
            }
            None => row,
        };
        if default_model.is_some() || workspace_instructions.is_some() {
            integrations::update_workspace_defaults(
                &mut tx,
                space_id,
                default_model,
                workspace_instructions,
            )
            .await?;
        }
        let effective = integrations::get_space_settings(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(space_settings_view(effective))
    }

    async fn update_workspace_models(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        embedding_model: Option<Option<String>>,
        speech_model: Option<Option<String>>,
        transcription_model: Option<Option<String>>,
    ) -> Result<SpaceSettingsView, StoreError> {
        let previous = {
            let mut lookup = self.begin(tenant_id).await?;
            let settings = integrations::get_space_settings(&mut lookup, space_id).await?;
            lookup.commit().await?;
            settings.embedding_model
        };
        if let Some(Some(selector)) = embedding_model.as_ref() {
            let actor_user_id = current_actor()
                .filter(|actor| actor.tenant_id == tenant_id)
                .map(|actor| actor.user_id);
            let resolved = self
                .model_resolver
                .resolve_reference(
                    tenant_id,
                    space_id,
                    actor_user_id,
                    selector,
                    ModelRole::Embedding,
                )
                .await
                .map_err(|err| StoreError::Conflict(format!("{}: {err}", err.code())))?;
            let vectors = resolved
                .provider
                .embed(EmbedRequest {
                    model: resolved.reference.model().to_owned(),
                    input: vec!["embedding dimension check".to_owned()],
                })
                .await
                .map_err(|err| {
                    StoreError::Conflict(format!(
                        "model_configuration_unavailable: embedding probe failed: {err}"
                    ))
                })?;
            if vectors
                .first()
                .is_none_or(|vector| vector.len() != lanting_knowledge::SCHEMA_EMBEDDING_DIM)
            {
                return Err(StoreError::Conflict(
                    "model_configuration_unavailable: embedding model must return 1536 dimensions"
                        .to_owned(),
                ));
            }
        }
        let mut tx = self.begin(tenant_id).await?;
        integrations::update_function_models(
            &mut tx,
            space_id,
            embedding_model.clone(),
            speech_model,
            transcription_model,
        )
        .await?;
        if embedding_model
            .as_ref()
            .is_some_and(|next| next != &previous)
        {
            integrations::reset_workspace_embeddings(&mut tx, space_id).await?;
        }
        let effective = integrations::get_space_settings(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(space_settings_view(effective))
    }

    async fn update_agent_store_policy(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        browsing_enabled: Option<bool>,
        publishing_enabled: Option<bool>,
    ) -> Result<SpaceSettingsView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = integrations::get_space_settings(&mut tx, space_id).await?;
        let browsing = browsing_enabled.unwrap_or(current.agent_store_browsing_enabled);
        let publishing = publishing_enabled.unwrap_or(current.agent_store_publishing_enabled);
        let row = integrations::update_agent_store_policy(&mut tx, space_id, browsing, publishing)
            .await?;
        if !publishing {
            agent_store::unpublish_all_for_space(&mut tx, space_id).await?;
        }
        tx.commit().await?;
        Ok(space_settings_view(row))
    }

    async fn list_workspace_domains(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<WorkspaceDomainView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = workspace_domains::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(workspace_domain_view).collect())
    }

    async fn create_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        domain: &str,
        auto_join_role: lanting_authz::Role,
    ) -> Result<WorkspaceDomainView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = workspace_domains::create(
            &mut tx,
            workspace_domains::NewWorkspaceDomain {
                space_id,
                domain,
                auto_join_role,
                created_by_user_id,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(workspace_domain_view(row))
    }

    async fn get_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<WorkspaceDomainView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = workspace_domains::get(&mut tx, space_id, id)
            .await?
            .ok_or_else(|| StoreError::not_found("workspace domain", id))?;
        tx.commit().await?;
        Ok(workspace_domain_view(row))
    }

    async fn mark_workspace_domain_verified(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
        token: &str,
    ) -> Result<WorkspaceDomainView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = workspace_domains::mark_verified(&mut tx, space_id, id, token).await?;
        tx.commit().await?;
        Ok(workspace_domain_view(row))
    }

    async fn delete_workspace_domain(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        workspace_domains::delete(&mut tx, space_id, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn get_audit_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = audit_webhooks::get(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(audit_webhook_view(row, None))
    }

    async fn update_audit_webhook(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        enabled: bool,
        endpoint: &str,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = audit_webhooks::get(&mut tx, space_id).await?;
        let (ciphertext, nonce, secret) = if let Some(row) = existing {
            (row.secret_ciphertext, row.secret_nonce, None)
        } else {
            let secret = new_audit_webhook_secret();
            let (ciphertext, nonce) = encrypt_audit_webhook_secret(self.cipher.as_ref(), &secret)?;
            (ciphertext, nonce, Some(secret))
        };
        let row = audit_webhooks::upsert(
            &mut tx,
            audit_webhooks::NewAuditWebhook {
                space_id,
                enabled,
                endpoint,
                secret_ciphertext: &ciphertext,
                secret_nonce: &nonce,
                created_by_user_id,
            },
        )
        .await?;
        if !enabled {
            audit_webhooks::delete_pending(&mut tx, space_id).await?;
        }
        tx.commit().await?;
        Ok(audit_webhook_view(Some(row), secret))
    }

    async fn rotate_audit_webhook_secret(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<AuditWebhookView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        if audit_webhooks::get(&mut tx, space_id).await?.is_none() {
            return Err(StoreError::Conflict(
                "configure the audit webhook before rotating its secret".to_owned(),
            ));
        }
        let secret = new_audit_webhook_secret();
        let (ciphertext, nonce) = encrypt_audit_webhook_secret(self.cipher.as_ref(), &secret)?;
        let row = audit_webhooks::rotate_secret(&mut tx, space_id, &ciphertext, &nonce).await?;
        tx.commit().await?;
        Ok(audit_webhook_view(Some(row), Some(secret)))
    }

    async fn record_audit(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        action: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        audit::record(&mut tx, space_id, user_id, action, "", None).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn cancel_descendants(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
    ) -> Result<Vec<RunId>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let ids = runs::cancel_descendants(&mut tx, run_id).await?;
        tx.commit().await?;
        Ok(ids)
    }

    async fn create_pat(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        role: lanting_authz::Role,
        name: &str,
        scopes: Vec<String>,
    ) -> Result<PatView, StoreError> {
        let token = format!(
            "lanting_{}_{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        let row = self
            .store
            .create_pat(tenant_id, space_id, user_id, name, &hash, role, &scopes)
            .await?;
        Ok(PatView {
            id: row.id,
            name: row.name,
            scopes: row.scopes,
            created_at: row.created_at,
            revoked_at: row.revoked_at,
            token: Some(token),
        })
    }

    async fn list_pats(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<PatView>, StoreError> {
        Ok(self
            .store
            .list_pats(tenant_id, space_id)
            .await?
            .into_iter()
            .map(|row| PatView {
                id: row.id,
                name: row.name,
                scopes: row.scopes,
                created_at: row.created_at,
                revoked_at: row.revoked_at,
                token: None,
            })
            .collect())
    }

    async fn revoke_pat(&self, tenant_id: TenantId, id: Uuid) -> Result<(), StoreError> {
        self.store.revoke_pat(tenant_id, id).await
    }

    async fn list_service_accounts(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ServiceAccountView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = service_accounts::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(service_account_view).collect())
    }

    async fn get_service_account(
        &self,
        tenant_id: TenantId,
        id: Uuid,
    ) -> Result<ServiceAccountView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = service_accounts::get(&mut tx, id).await?;
        tx.commit().await?;
        Ok(service_account_view(row))
    }

    async fn create_service_account(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        name: &str,
        role: lanting_authz::Role,
    ) -> Result<ServiceAccountView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = service_accounts::create(
            &mut tx,
            service_accounts::NewServiceAccount {
                space_id,
                name,
                role,
                created_by_user_id,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(service_account_view(row))
    }

    async fn set_service_account_enabled(
        &self,
        tenant_id: TenantId,
        id: Uuid,
        enabled: bool,
    ) -> Result<ServiceAccountView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = service_accounts::set_enabled(&mut tx, id, enabled).await?;
        tx.commit().await?;
        Ok(service_account_view(row))
    }

    async fn delete_service_account(
        &self,
        tenant_id: TenantId,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        service_accounts::delete(&mut tx, id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_service_account_tokens(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        service_account_id: Uuid,
    ) -> Result<Vec<ServiceAccountTokenView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = service_accounts::list_tokens(&mut tx, space_id, service_account_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(service_account_token_view).collect())
    }

    async fn create_service_account_token(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by_user_id: UserId,
        service_account_id: Uuid,
        name: &str,
        scopes: Vec<String>,
        expires_at: DateTime<Utc>,
    ) -> Result<ServiceAccountTokenView, StoreError> {
        let token = format!(
            "{SERVICE_ACCOUNT_TOKEN_PREFIX}{}_{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        let mut tx = self.begin(tenant_id).await?;
        let row = service_accounts::create_token(
            &mut tx,
            service_accounts::NewServiceAccountToken {
                space_id,
                service_account_id,
                name,
                token_hash: &hash,
                scopes: &scopes,
                expires_at,
                created_by_user_id,
            },
        )
        .await?;
        tx.commit().await?;
        let mut view = service_account_token_view(row);
        view.token = Some(token);
        Ok(view)
    }

    async fn revoke_service_account_token(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        service_account_id: Uuid,
        token_id: Uuid,
    ) -> Result<ServiceAccountTokenView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row =
            service_accounts::revoke_token(&mut tx, space_id, service_account_id, token_id).await?;
        tx.commit().await?;
        Ok(service_account_token_view(row))
    }

    async fn authenticate_pat(
        &self,
        token: &str,
    ) -> Result<Option<lanting_auth::Principal>, StoreError> {
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        Ok(self
            .store
            .lookup_pat(&hash)
            .await?
            .map(|p| lanting_auth::Principal {
                tenant_id: p.tenant_id,
                space_id: p.space_id,
                user_id: p.user_id,
                role: p.role,
            }))
    }

    async fn authenticate_scim_token(
        &self,
        token: &str,
    ) -> Result<Option<ScimTokenAuth>, StoreError> {
        let hash = hex::encode(Sha256::digest(token.as_bytes()));
        let Some(pat) = self.store.lookup_pat(&hash).await? else {
            return Ok(None);
        };
        if !pat.scopes.iter().any(|scope| scope == "scim") {
            return Ok(Some(ScimTokenAuth::InsufficientScope));
        }
        if !matches!(
            pat.role,
            lanting_authz::Role::Owner | lanting_authz::Role::Admin
        ) {
            return Ok(Some(ScimTokenAuth::Forbidden));
        }
        Ok(Some(ScimTokenAuth::Authorized(Principal {
            tenant_id: pat.tenant_id,
            space_id: pat.space_id,
            user_id: pat.user_id,
            role: pat.role,
        })))
    }

    async fn list_scim_users(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<ScimUserView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = scim_users::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(scim_user_view).collect())
    }

    async fn get_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<ScimUserView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = scim_users::get(&mut tx, space_id, user_id)
            .await?
            .ok_or_else(|| StoreError::not_found("scim user", user_id))?;
        tx.commit().await?;
        Ok(scim_user_view(row))
    }

    async fn create_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        external_id: Option<&str>,
        user_name: &str,
        display_name: &str,
        active: bool,
    ) -> Result<ScimUserView, StoreError> {
        let email = user_name.trim().to_ascii_lowercase();
        let display_name = display_name.trim();
        let display_name = if display_name.is_empty() {
            email.as_str()
        } else {
            display_name
        };
        let mut tx = self.begin(tenant_id).await?;
        if let Some(existing) = users::find_by_email(&mut tx, &email).await?
            && (memberships::get(&mut tx, space_id, existing.id)
                .await?
                .is_some()
                || scim_users::get(&mut tx, space_id, existing.id)
                    .await?
                    .is_some())
        {
            return Err(StoreError::Conflict(
                "a user with this userName already exists".to_owned(),
            ));
        }
        let user = users::upsert_by_email(&mut tx, &email, display_name).await?;
        let user = users::update_identity(&mut tx, user.id, &email, display_name).await?;
        if active {
            memberships::upsert(&mut tx, space_id, user.id, lanting_authz::Role::Member).await?;
        }
        let row = scim_users::upsert(
            &mut tx,
            space_id,
            user.id,
            external_id,
            &user.email,
            &user.display_name,
            lanting_authz::Role::Member,
            active,
        )
        .await?;
        tx.commit().await?;
        Ok(scim_user_view(row))
    }

    async fn update_scim_user(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        update: ScimUserUpdate,
    ) -> Result<ScimUserView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = scim_users::get(&mut tx, space_id, user_id)
            .await?
            .ok_or_else(|| StoreError::not_found("scim user", user_id))?;
        let external_id = match update.external_id {
            Some(value) => value
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            None => current.external_id.clone(),
        };
        let user_name = update
            .user_name
            .unwrap_or_else(|| current.user_name.clone())
            .trim()
            .to_ascii_lowercase();
        let display_name = update
            .display_name
            .unwrap_or_else(|| current.display_name.clone());
        let display_name = display_name.trim();
        let display_name = if display_name.is_empty() {
            user_name.as_str()
        } else {
            display_name
        };
        let active = update.active.unwrap_or(current.active);
        let membership = memberships::get(&mut tx, space_id, user_id).await?;
        if active && membership.is_none() {
            memberships::upsert(&mut tx, space_id, user_id, current.role).await?;
        } else if !active && membership.is_some() {
            if current.role == lanting_authz::Role::Owner
                && memberships::owner_count(&mut tx, space_id).await? <= 1
            {
                return Err(StoreError::Conflict(
                    "the last owner of a space cannot be deactivated".to_owned(),
                ));
            }
            pats::revoke_for_user(&mut tx, space_id, user_id).await?;
            memberships::delete(&mut tx, space_id, user_id).await?;
        }
        users::update_identity(&mut tx, user_id, &user_name, display_name).await?;
        let row = scim_users::upsert(
            &mut tx,
            space_id,
            user_id,
            external_id.as_deref(),
            &user_name,
            display_name,
            current.role,
            active,
        )
        .await?;
        tx.commit().await?;
        Ok(scim_user_view(row))
    }

    async fn me(&self, identity: &AuthenticatedIdentity) -> Result<MeView, StoreError> {
        let mut tx = self.begin(identity.tenant_id).await?;
        let user = if identity.is_dev || identity.issuer == "local" {
            users::get(&mut tx, identity.user_id).await?
        } else {
            match identities::find_user(&mut tx, &identity.issuer, &identity.subject).await? {
                Some(user) => user,
                None => {
                    tx.commit().await?;
                    return Ok(MeView {
                        user_id: identity.user_id,
                        email: identity.email.clone().unwrap_or_default(),
                        display_name: identity
                            .display_name
                            .clone()
                            .or_else(|| identity.email.clone())
                            .unwrap_or_default(),
                        tenant_id: identity.tenant_id,
                        memberships: Vec::new(),
                        preferences: serde_json::json!({}),
                        must_change_password: false,
                        setup_completed: true,
                    });
                }
            }
        };
        let auth_status = local_auth::get_status(&mut tx, user.id).await?;
        let memberships = memberships::list_for_user(&mut tx, user.id).await?;
        tx.commit().await?;
        Ok(MeView {
            user_id: user.id,
            email: user.email,
            display_name: user.display_name,
            tenant_id: identity.tenant_id,
            memberships: memberships.into_iter().map(membership_view).collect(),
            preferences: user.preferences,
            must_change_password: auth_status.must_change_password,
            setup_completed: auth_status.setup_completed,
        })
    }

    async fn update_me(
        &self,
        identity: &AuthenticatedIdentity,
        display_name: Option<&str>,
        preferences: Option<serde_json::Value>,
    ) -> Result<MeView, StoreError> {
        let mut tx = self.begin(identity.tenant_id).await?;
        let user = if identity.is_dev || identity.issuer == "local" {
            users::get(&mut tx, identity.user_id).await?
        } else {
            match identities::find_user(&mut tx, &identity.issuer, &identity.subject).await? {
                Some(user) => user,
                None => {
                    let email = identity.email.clone().ok_or_else(|| {
                        StoreError::Conflict("email is required to create a profile".to_owned())
                    })?;
                    let name = identity.display_name.as_deref().unwrap_or(email.as_str());
                    let user = users::upsert_by_email(&mut tx, &email, name).await?;
                    identities::upsert(
                        &mut tx,
                        user.id,
                        &identity.issuer,
                        &identity.subject,
                        Some(&email),
                    )
                    .await?;
                    user
                }
            }
        };
        let auth_status = local_auth::get_status(&mut tx, user.id).await?;
        let updated = users::update_profile(&mut tx, user.id, display_name, preferences).await?;
        let memberships = memberships::list_for_user(&mut tx, updated.id).await?;
        tx.commit().await?;
        Ok(MeView {
            user_id: updated.id,
            email: updated.email,
            display_name: updated.display_name,
            tenant_id: identity.tenant_id,
            memberships: memberships.into_iter().map(membership_view).collect(),
            preferences: updated.preferences,
            must_change_password: auth_status.must_change_password,
            setup_completed: auth_status.setup_completed,
        })
    }

    async fn get_builder_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<BuilderProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let user = users::get(&mut tx, user_id).await?;
        let profile = builder_profiles::get(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(builder_profile_view(profile, &user.display_name))
    }

    async fn update_builder_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        display_name: &str,
        website_url: Option<&str>,
        domain: Option<&str>,
    ) -> Result<BuilderProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row =
            builder_profiles::upsert(&mut tx, user_id, display_name, website_url, domain).await?;
        tx.commit().await?;
        Ok(builder_profile_view(Some(row), display_name))
    }

    async fn mark_builder_domain_verified(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        token: &str,
    ) -> Result<BuilderProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = builder_profiles::mark_verified(&mut tx, user_id, token).await?;
        tx.commit().await?;
        Ok(builder_profile_view(Some(row), ""))
    }

    async fn get_my_public_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let profile = load_my_public_profile(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(profile)
    }

    async fn update_my_public_profile(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        slug: &str,
        bio: &str,
        is_public: bool,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        public_profiles::upsert(&mut tx, user_id, slug, bio, is_public).await?;
        let profile = load_my_public_profile(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(profile)
    }

    async fn add_my_public_profile_site(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        public_profiles::add_site(&mut tx, user_id, site_id).await?;
        let profile = load_my_public_profile(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(profile)
    }

    async fn remove_my_public_profile_site(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        site_id: Uuid,
    ) -> Result<MyPublicProfileView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        public_profiles::remove_site(&mut tx, user_id, site_id).await?;
        let profile = load_my_public_profile(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(profile)
    }

    async fn public_profile(&self, slug: &str) -> Result<Option<PublicProfileView>, StoreError> {
        Ok(self
            .store
            .lookup_public_profile(slug)
            .await?
            .map(|(profile, display_name, sites)| {
                public_profile_view(display_name, profile, sites)
            }))
    }

    async fn export_my_data(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<serde_json::Value, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let user = users::get(&mut tx, user_id).await?;
        let memberships = memberships::list_for_user(&mut tx, user_id).await?;
        let session_rows = sessions::list_for_export(&mut tx, space_id).await?;
        let mut exported_sessions = Vec::with_capacity(session_rows.len());
        for session in &session_rows {
            let rows = messages::list_all_by_session(&mut tx, session.id).await?;
            exported_sessions.push(serde_json::json!({
                "session": session_view(session.clone()),
                "messages": rows.into_iter().map(message_view).collect::<Vec<_>>(),
            }));
        }
        let memories = memories::list_for_user(&mut tx, space_id, user_id)
            .await?
            .into_iter()
            .map(memory_view)
            .collect::<Vec<_>>();
        let prompts = prompts::list(&mut tx, space_id, user_id)
            .await?
            .into_iter()
            .map(prompt_view)
            .collect::<Vec<_>>();
        let webhooks: HashMap<Uuid, lanting_store::TaskWebhookRow> =
            task_webhooks::list_active_for_space(&mut tx, space_id)
                .await?
                .into_iter()
                .map(|webhook| (webhook.task_id, webhook))
                .collect();
        let tasks = tasks::list(&mut tx, space_id)
            .await?
            .into_iter()
            .filter(|task| task.user_id == Some(user_id))
            .map(|task| {
                let webhook = webhooks.get(&task.id);
                task_view(task, webhook)
            })
            .collect::<Vec<_>>();
        let artifacts = artifacts::list_for_export(&mut tx, space_id)
            .await?
            .into_iter()
            .map(artifact_view)
            .collect::<Vec<_>>();
        let drafts = session_drafts::list_for_space_user(&mut tx, space_id, user_id)
            .await?
            .into_iter()
            .map(|draft| {
                serde_json::json!({
                    "session_id": draft.session_id,
                    "text": draft.text,
                    "updated_at": draft.updated_at,
                })
            })
            .collect::<Vec<_>>();
        let pulse_digests = pulse::list_for_user(&mut tx, space_id, user_id, 100)
            .await?
            .into_iter()
            .map(pulse_view)
            .collect::<Vec<_>>();
        let notifications = notifications::list_for_user(&mut tx, space_id, user_id, 200)
            .await?
            .into_iter()
            .map(notification_view)
            .collect::<Vec<_>>();
        let files = user_files::list(
            &mut tx,
            space_id,
            user_id,
            None,
            user_files::MAX_LIST_LIMIT,
            0,
        )
        .await?
        .into_iter()
        .map(user_file_view)
        .collect::<Vec<_>>();
        let public_profile = load_my_public_profile(&mut tx, user_id).await?;
        let github_connection = github_connections::get(&mut tx, space_id, user_id)
            .await?
            .map(GitHubConnectionView::from_row)
            .unwrap_or_else(GitHubConnectionView::disconnected);
        tx.commit().await?;
        Ok(serde_json::json!({
            "exported_at": Utc::now(),
            "user": {
                "user_id": user.id,
                "email": user.email,
                "display_name": user.display_name,
                "preferences": user.preferences,
            },
            "tenant_id": tenant_id,
            "space_id": space_id,
            "memberships": memberships.into_iter().map(membership_view).collect::<Vec<_>>(),
            "sessions": exported_sessions,
            "memories": memories,
            "prompts": prompts,
            "tasks": tasks,
            "artifacts": artifacts,
            "drafts": drafts,
            "pulse": pulse_digests,
            "notifications": notifications,
            "files": files,
            "public_profile": public_profile,
            "github_connection": github_connection,
        }))
    }

    async fn preview_workspace_import(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: &WorkspaceImportInput,
    ) -> Result<WorkspaceImportPreview, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = load_import_existing(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(import_preview_from_existing(input, &existing))
    }

    async fn import_workspace(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        input: WorkspaceImportInput,
    ) -> Result<WorkspaceImportResult, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let existing = load_import_existing(&mut tx, space_id, user_id).await?;
        let preview = import_preview_from_existing(&input, &existing);
        let mut imported = ImportCounts::default();
        let mut skipped = ImportCounts::default();
        let mut warnings = preview.warnings.clone();
        let mut project_ids = existing.projects.clone();
        let mut created_project_ids = Vec::new();
        let mut session_ids = Vec::new();
        let mut agent_ids = Vec::new();

        let bundle = input.payload;
        let instructions = bundle.custom_instructions.trim();
        if !instructions.is_empty() {
            if existing.custom_instructions.contains(instructions) {
                skipped.custom_instructions = 1;
            } else {
                let user = users::get(&mut tx, user_id).await?;
                let mut preferences = user.preferences;
                if !preferences.is_object() {
                    preferences = serde_json::json!({});
                }
                let mut merged = if existing.custom_instructions.is_empty() {
                    instructions.to_owned()
                } else {
                    format!("{}\n\n{instructions}", existing.custom_instructions)
                };
                if merged.chars().count() > 4_000 {
                    merged = merged.chars().take(4_000).collect();
                    warnings.push(
                        "custom instructions exceeded 4000 characters and were truncated"
                            .to_owned(),
                    );
                }
                preferences["custom_instructions"] = serde_json::json!(merged);
                users::update_profile(&mut tx, user_id, None, Some(preferences)).await?;
                imported.custom_instructions = 1;
            }
        }

        for project in bundle.projects {
            let key = project.name.trim().to_ascii_lowercase();
            if project_ids.contains_key(&key) {
                skipped.projects += 1;
                continue;
            }
            let row = projects::create(
                &mut tx,
                projects::NewProject {
                    space_id,
                    name: project.name.trim(),
                    instructions: project.instructions.trim(),
                    default_model: project.default_model.as_deref(),
                    repository_url: None,
                    visibility: "space",
                    created_by_user_id: Some(user_id),
                },
            )
            .await?;
            project_ids.insert(key, row.id);
            created_project_ids.push(row.id);
            imported.projects += 1;
        }

        let mut session_titles = existing.sessions.clone();
        for chat in bundle.chats {
            let title = chat.title.trim();
            let key = title.to_ascii_lowercase();
            if session_titles.contains(&key) {
                skipped.chats += 1;
                skipped.messages += chat.messages.len();
                continue;
            }
            let project_id = chat
                .project
                .as_deref()
                .and_then(|name| project_ids.get(&name.trim().to_ascii_lowercase()).copied());
            if let Some(name) = chat.project.as_deref()
                && project_id.is_none()
            {
                warnings.push(format!(
                    "chat {title} references unknown project {}; imported without a project",
                    name.trim()
                ));
            }
            let session = sessions::create(
                &mut tx,
                sessions::NewSession {
                    space_id,
                    project_id,
                    title,
                    temporary: false,
                    group_chat: false,
                    created_by_user_id: Some(user_id),
                },
            )
            .await?;
            session_titles.insert(key);
            imported.chats += 1;
            for message in chat.messages {
                let role = match message.role {
                    ImportMessageRole::User => Role::User,
                    ImportMessageRole::Assistant => Role::Assistant,
                };
                let parts = [Part::Text {
                    text: message.content.trim().to_owned(),
                }];
                messages::insert_with_author(
                    &mut tx,
                    messages::NewMessage {
                        session_id: session.id,
                        role,
                        parts: &parts,
                        run_id: None,
                    },
                    (role == Role::User).then_some(user_id),
                )
                .await?;
                imported.messages += 1;
            }
            session_ids.push(session.id);
        }

        let mut memory_contents = existing.memories.clone();
        for memory in bundle.memories {
            let content = memory.content.trim();
            if memory_contents.contains(content) {
                skipped.memories += 1;
                continue;
            }
            memories::create(
                &mut tx,
                memories::NewMemory {
                    space_id,
                    project_id: None,
                    user_id: Some(user_id),
                    scope: lanting_store::MemoryScope::User,
                    content: content.to_owned(),
                    pinned: memory.pinned,
                    source_session_id: None,
                    source_message_id: None,
                },
            )
            .await?;
            memory_contents.insert(content.to_owned());
            imported.memories += 1;
        }

        let mut prompt_titles = existing.prompts.clone();
        for prompt in bundle.prompts {
            let title = prompt.title.trim();
            let key = title.to_ascii_lowercase();
            if prompt_titles.contains(&key) {
                skipped.prompts += 1;
                continue;
            }
            prompts::create(&mut tx, space_id, user_id, title, prompt.body.trim()).await?;
            prompt_titles.insert(key);
            imported.prompts += 1;
        }

        let mut skill_names = existing.skills.clone();
        for skill in bundle.skills {
            let name = skill.name.trim();
            let key = name.to_ascii_lowercase();
            if skill_names.contains(&key) {
                skipped.skills += 1;
                continue;
            }
            integrations::create_skill(
                &mut tx,
                integrations::NewSkill {
                    space_id,
                    name,
                    description: skill.description.trim(),
                    version: skill.version.trim(),
                    body: skill.body.trim(),
                    scripts: &[],
                    assets: &[],
                    source_url: None,
                },
            )
            .await?;
            skill_names.insert(key);
            imported.skills += 1;
        }

        let mut mcp_names = existing.mcp_servers.clone();
        for server in bundle.mcp_servers {
            let name = server.name.trim();
            let key = name.to_ascii_lowercase();
            if mcp_names.contains(&key) {
                skipped.mcp_servers += 1;
                continue;
            }
            let args = serde_json::json!(server.args);
            let oauth = serde_json::json!({});
            let approval_policy = if server.approval_policy.trim().is_empty() {
                "ask"
            } else {
                server.approval_policy.trim()
            };
            integrations::create_mcp_server(
                &mut tx,
                integrations::NewMcpServer {
                    space_id,
                    name,
                    transport: server.transport.trim(),
                    endpoint: server.endpoint.as_deref(),
                    command: server.command.as_deref(),
                    args,
                    bearer_ciphertext: None,
                    bearer_nonce: None,
                    oauth: &oauth,
                    allowed_tools: &server.allowed_tools,
                    approval_policy,
                },
            )
            .await?;
            mcp_names.insert(key);
            imported.mcp_servers += 1;
        }

        let mut hook_names = existing.hooks.clone();
        for hook in bundle.hooks {
            let name = hook.name.trim();
            let key = name.to_ascii_lowercase();
            if hook_names.contains(&key) {
                skipped.hooks += 1;
                continue;
            }
            let handler_type = if hook.handler_type.trim().is_empty() {
                if hook.server_name.is_some() && hook.tool_name.is_some() {
                    "mcp_tool"
                } else {
                    "command"
                }
            } else {
                hook.handler_type.trim()
            };
            let input_template = if hook.input_template.is_object() {
                hook.input_template
            } else {
                serde_json::json!({})
            };
            hooks::create(
                &mut tx,
                hooks::NewAgentHook {
                    space_id,
                    name,
                    event: hook.event.trim(),
                    matcher: hook.matcher.trim(),
                    handler_type,
                    server_name: hook.server_name.as_deref(),
                    tool_name: hook.tool_name.as_deref(),
                    command: hook.command.as_deref(),
                    input_template: &input_template,
                    timeout_secs: hook.timeout_secs,
                    enabled: hook.enabled,
                    created_by_user_id: user_id,
                },
            )
            .await?;
            hook_names.insert(key);
            imported.hooks += 1;
        }

        let mut agent_names = existing.agents.clone();
        for agent in bundle.agents {
            let name = agent.name.trim();
            let key = name.to_ascii_lowercase();
            if agent_names.contains(&key) {
                skipped.agents += 1;
                continue;
            }
            let actions = serde_json::json!([]);
            let row = agents::create(
                &mut tx,
                agents::NewAgent {
                    space_id,
                    role: "",
                    name,
                    description: agent.description.trim(),
                    system_prompt: agent.system_prompt.trim(),
                    model: agent.model.trim(),
                    tools: &agent.tools,
                    skills: &agent.skills,
                    mcp_server_ids: &[],
                    budget: agent.budget,
                    conversation_starters: &agent.conversation_starters,
                    knowledge_collection_ids: &[],
                    actions: &actions,
                    created_by_user_id: user_id,
                    visibility: "team",
                },
            )
            .await?;
            agent_names.insert(key);
            agent_ids.push(row.id);
            imported.agents += 1;
        }

        tx.commit().await?;
        Ok(WorkspaceImportResult {
            source: input.source,
            imported,
            skipped,
            warnings,
            needs_setup: preview.needs_setup,
            project_ids: created_project_ids,
            session_ids,
            agent_ids,
        })
    }

    async fn delete_my_account(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let memberships = memberships::list_for_user(&mut tx, user_id).await?;
        for membership in &memberships {
            ensure_deletions_allowed(&mut tx, membership.space_id).await?;
            if membership.role == lanting_authz::Role::Owner
                && memberships::owner_count(&mut tx, membership.space_id).await? <= 1
            {
                return Err(StoreError::Conflict(
                    "transfer ownership of your spaces before deleting the account".to_owned(),
                ));
            }
        }
        users::delete(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_spaces(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<MembershipView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = memberships::list_for_user(&mut tx, user_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(membership_view).collect())
    }

    async fn create_space(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        input: CreateSpaceInput,
    ) -> Result<MembershipView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let space = spaces::create_with(
            &mut tx,
            &input.name,
            &input.description,
            input.parent_space_id,
            input.inherit_from_parent,
        )
        .await?;
        if let Some(models) = input.allowed_models.as_deref() {
            integrations::update_allowed_models(&mut tx, space.id, models).await?;
        }
        if input.default_model.is_some() || input.workspace_instructions.is_some() {
            integrations::update_workspace_defaults(
                &mut tx,
                space.id,
                Some(input.default_model),
                input.workspace_instructions.as_deref(),
            )
            .await?;
        }
        let membership =
            memberships::upsert(&mut tx, space.id, user_id, lanting_authz::Role::Owner).await?;
        tx.commit().await?;
        Ok(membership_view(membership))
    }

    async fn update_space(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        input: UpdateSpaceInput,
    ) -> Result<SpaceView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = spaces::update_details(
            &mut tx,
            space_id,
            &input.name,
            input.description.as_deref(),
            input.parent_space_id,
            input.inherit_from_parent,
        )
        .await?;
        if let Some(models) = input.allowed_models.as_deref() {
            integrations::update_allowed_models(&mut tx, space_id, models).await?;
        }
        if input.default_model.is_some() || input.workspace_instructions.is_some() {
            integrations::update_workspace_defaults(
                &mut tx,
                space_id,
                input.default_model,
                input.workspace_instructions.as_deref(),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(space_view(row))
    }

    async fn delete_space(&self, tenant_id: TenantId, space_id: SpaceId) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        ensure_deletions_allowed(&mut tx, space_id).await?;
        spaces::delete(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn list_members(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<MemberView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = memberships::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(member_view).collect())
    }

    async fn update_member_role(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        role: lanting_authz::Role,
    ) -> Result<MemberView, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = memberships::get(&mut tx, space_id, user_id)
            .await?
            .ok_or_else(|| StoreError::not_found("membership", user_id))?;
        if current.role == lanting_authz::Role::Owner
            && role != lanting_authz::Role::Owner
            && memberships::owner_count(&mut tx, space_id).await? <= 1
        {
            return Err(StoreError::Conflict(
                "the last owner of a space cannot be demoted".to_owned(),
            ));
        }
        let row = memberships::update_role(&mut tx, space_id, user_id, role).await?;
        tx.commit().await?;
        Ok(member_view(row))
    }

    async fn remove_member(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let current = memberships::get(&mut tx, space_id, user_id)
            .await?
            .ok_or_else(|| StoreError::not_found("membership", user_id))?;
        if current.role == lanting_authz::Role::Owner
            && memberships::owner_count(&mut tx, space_id).await? <= 1
        {
            return Err(StoreError::Conflict(
                "the last owner of a space cannot be removed".to_owned(),
            ));
        }
        pats::revoke_for_user(&mut tx, space_id, user_id).await?;
        memberships::delete(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn create_invitation(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        created_by: UserId,
        email: &str,
        role: lanting_authz::Role,
    ) -> Result<CreatedInvitationView, StoreError> {
        let token = format!(
            "lanting_invite_{}_{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
        let mut tx = self.begin(tenant_id).await?;
        let row = invitations::create(
            &mut tx,
            invitations::NewInvitation {
                space_id,
                email,
                role,
                token_hash: &token_hash,
                created_by: Some(created_by),
                expires_at: Utc::now() + Duration::days(7),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(CreatedInvitationView {
            invitation: invitation_view(row),
            token,
        })
    }

    async fn list_invitations(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<InvitationView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = invitations::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(invitation_view).collect())
    }

    async fn revoke_invitation(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        invitation_id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let row = invitations::revoke(&mut tx, invitation_id).await?;
        if row.space_id != space_id {
            return Err(StoreError::not_found("invitation", invitation_id));
        }
        tx.commit().await?;
        Ok(())
    }

    async fn accept_invitation(
        &self,
        identity: &AuthenticatedIdentity,
        token: &str,
    ) -> Result<MeView, StoreError> {
        let email = identity
            .email
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| StoreError::Conflict("OIDC email claim is required".to_owned()))?;
        let email = email.to_ascii_lowercase();
        let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
        let now = Utc::now();
        let mut tx = self.begin(identity.tenant_id).await?;
        let invitation = invitations::find_live_for_update(&mut tx, &token_hash, now)
            .await?
            .ok_or_else(|| StoreError::Conflict("invitation is invalid or expired".to_owned()))?;
        if invitation.email != email {
            return Err(StoreError::Conflict(
                "the authenticated email does not match the invitation".to_owned(),
            ));
        }
        if let Some(existing) =
            identities::find_user(&mut tx, &identity.issuer, &identity.subject).await?
            && existing.email != email
        {
            return Err(StoreError::Conflict(
                "this OIDC identity is already bound to another user".to_owned(),
            ));
        }
        let display_name = identity.display_name.as_deref().unwrap_or(email.as_str());
        let user = users::upsert_by_email(&mut tx, &email, display_name).await?;
        identities::upsert(
            &mut tx,
            user.id,
            &identity.issuer,
            &identity.subject,
            Some(&email),
        )
        .await?;
        memberships::upsert(&mut tx, invitation.space_id, user.id, invitation.role).await?;
        invitations::accept(&mut tx, invitation.id, user.id, now).await?;
        let rows = memberships::list_for_user(&mut tx, user.id).await?;
        tx.commit().await?;
        Ok(MeView {
            user_id: user.id,
            email: user.email,
            display_name: user.display_name,
            tenant_id: identity.tenant_id,
            memberships: rows.into_iter().map(membership_view).collect(),
            preferences: user.preferences,
            must_change_password: false,
            setup_completed: true,
        })
    }

    async fn complete_saml_login(
        &self,
        input: SamlLoginCompletion,
    ) -> Result<Option<UserId>, StoreError> {
        let mut tx = self.store.begin_tenant(input.tenant_id).await?;
        if !saml::record_assertion(&mut tx, &input.assertion_id, input.replay_until).await? {
            return Ok(None);
        }
        let user = if let Some(existing) =
            identities::find_user(&mut tx, &input.issuer, &input.subject).await?
        {
            existing
        } else {
            users::upsert_by_email(&mut tx, &input.email, &input.display_name).await?
        };
        identities::upsert(
            &mut tx,
            user.id,
            &input.issuer,
            &input.subject,
            Some(&input.email),
        )
        .await?;
        saml::create_auth_code(
            &mut tx,
            saml::NewSamlAuthCode {
                code_hash: &input.code_hash,
                tenant_id: input.tenant_id,
                user_id: user.id,
                issuer: &input.issuer,
                subject: &input.subject,
                email: &input.email,
                display_name: &input.display_name,
                redirect_uri: &input.redirect_uri,
                client_state: &input.client_state,
                expires_at: input.code_expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(Some(user.id))
    }

    async fn consume_saml_auth_code(
        &self,
        code_hash: &str,
    ) -> Result<Option<SamlAuthCodeRow>, StoreError> {
        self.store.consume_saml_auth_code(code_hash).await
    }

    async fn create_saml_auth_request(
        &self,
        input: SamlAuthRequestInput,
    ) -> Result<SamlAuthRequestRow, StoreError> {
        let mut tx = self.store.begin_tenant(input.tenant_id).await?;
        let row = saml::create_auth_request(
            &mut tx,
            saml::NewSamlAuthRequest {
                relay_state: &input.relay_state,
                request_id: &input.request_id,
                redirect_uri: &input.redirect_uri,
                client_state: &input.client_state,
                expires_at: input.expires_at,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    async fn consume_saml_auth_request(
        &self,
        relay_state: &str,
    ) -> Result<Option<SamlAuthRequestRow>, StoreError> {
        self.store.consume_saml_auth_request(relay_state).await
    }

    async fn ready(&self) -> Result<(), StoreError> {
        self.store.ping().await
    }

    async fn list_audit_events(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = audit::list(&mut tx, space_id, limit).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(audit_event_view).collect())
    }

    async fn list_audit_events_filtered(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        action: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AuditEventView>, StoreError> {
        let mut tx = self.begin(tenant_id).await?;
        let rows = audit::list_filtered(&mut tx, space_id, from, to, action, limit).await?;
        tx.commit().await?;
        Ok(rows.into_iter().map(audit_event_view).collect())
    }
}

/// Everything the HTTP handlers need.
#[derive(Clone)]
pub struct AppState {
    /// Storage operations.
    pub backend: Arc<dyn Backend>,
    /// Direct PostgreSQL store for authentication and effective team config.
    pub store: Option<Store>,
    /// Dev mode authentication.
    pub auth: AuthState,
    /// Redis client used to wake up SSE streams; `None` falls back to polling.
    pub redis: Option<redis::Client>,
    /// Cancellation markers written by `POST /runs/{id}/cancel`.
    pub cancel: Arc<CancelRegistry>,
    /// Daily run quota (`LANTING_QUOTA_MAX_RUNS_PER_DAY`); unlimited by default.
    pub quota: Quota,
    /// Connector to the `computerd` daemon behind `GET /computers/{id}/terminal`.
    pub terminal: Arc<dyn TerminalConnector>,
    /// Connector to the optional Selkies sidecar behind `/stream`.
    pub stream: Arc<dyn TerminalConnector>,
    /// Per-user gateway rate limiter.
    pub rate_limiter: RateLimiter,
    /// Command and filesystem operations on remote computers.
    pub computer_ops: Arc<dyn ComputerOps>,
    /// Optional S3-compatible object store for direct uploads.
    pub object_store: Option<S3Store>,
    /// In-process fan-out hub for collaborative artifact editing.
    pub collab: Arc<CollabHub>,
    /// DNS verifier for public builder domains.
    pub builder_verifier: Arc<dyn BuilderDomainVerifier>,
    /// Bounded video frame and audio extraction for uploaded videos.
    pub video_processor: Arc<dyn VideoProcessor>,
    /// Shared HMAC secret used to authenticate egress credential broker calls.
    pub egress_policy_secret: Option<Vec<u8>>,
    /// Encryption key for unified model-service credentials.
    pub model_cipher: Option<Cipher>,
    /// Reverse proxies trusted to supply X-Forwarded-For.
    pub trusted_proxy_cidrs: Arc<Vec<IpNet>>,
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
            store: None,
            auth,
            redis,
            cancel,
            quota: Quota::unlimited(),
            terminal: Arc::new(WsTerminalConnector::from_env()),
            stream: Arc::new(WsTerminalConnector::from_env_or(
                ENV_STREAM_URL,
                DEFAULT_STREAM_URL,
            )),
            rate_limiter: RateLimiter::from_env(),
            computer_ops: Arc::new(HttpComputerOps::from_env()),
            object_store: S3Store::from_env(),
            collab: Arc::new(CollabHub::new()),
            builder_verifier: Arc::new(HttpBuilderDomainVerifier::from_env()),
            video_processor: Arc::new(FfmpegVideoProcessor::from_env()),
            egress_policy_secret: std::env::var("LANTING_EGRESS_POLICY_SECRET")
                .ok()
                .map(String::into_bytes)
                .filter(|value| value.len() >= 32),
            model_cipher: Cipher::from_env().ok(),
            trusted_proxy_cidrs: Arc::new(crate::network_policy::trusted_proxy_cidrs_from_env()),
        }
    }

    /// Installs the shared store used by password login and team config.
    pub fn with_store(mut self, store: Store) -> Self {
        self.store = Some(store);
        self
    }

    /// Sets the daily run quota enforced by `POST /sessions/{id}/runs`.
    pub fn with_quota(mut self, quota: Quota) -> Self {
        self.quota = quota;
        self
    }

    /// Replaces the terminal connector (tests use a mock that never dials).
    pub fn with_terminal(mut self, terminal: Arc<dyn TerminalConnector>) -> Self {
        self.terminal = terminal;
        self
    }

    /// Replaces the optional desktop-stream connector.
    pub fn with_stream_connector(mut self, stream: Arc<dyn TerminalConnector>) -> Self {
        self.stream = stream;
        self
    }

    /// Replaces the per-user gateway rate limiter.
    pub fn with_rate_limiter(mut self, rate_limiter: RateLimiter) -> Self {
        self.rate_limiter = rate_limiter;
        self
    }

    /// Replaces the builder-domain verifier (tests use a deterministic double).
    pub fn with_builder_verifier(
        mut self,
        builder_verifier: Arc<dyn BuilderDomainVerifier>,
    ) -> Self {
        self.builder_verifier = builder_verifier;
        self
    }

    /// Replaces the video processor (tests use a deterministic double).
    pub fn with_video_processor(mut self, video_processor: Arc<dyn VideoProcessor>) -> Self {
        self.video_processor = video_processor;
        self
    }

    /// Replaces the remote-computer operations client.
    pub fn with_computer_ops(mut self, computer_ops: Arc<dyn ComputerOps>) -> Self {
        self.computer_ops = computer_ops;
        self
    }

    /// Replaces the shared egress-policy HMAC secret (tests use a fixed key).
    pub fn with_egress_policy_secret(mut self, secret: impl Into<Vec<u8>>) -> Self {
        self.egress_policy_secret = Some(secret.into());
        self
    }

    /// Replaces the model credential encryption key.
    pub fn with_model_cipher(mut self, cipher: Option<Cipher>) -> Self {
        self.model_cipher = cipher;
        self
    }

    /// Replaces trusted reverse-proxy CIDRs (tests use explicit peers).
    pub fn with_trusted_proxy_cidrs(mut self, cidrs: Vec<IpNet>) -> Self {
        self.trusted_proxy_cidrs = Arc::new(cidrs);
        self
    }

    /// Replaces the S3-compatible object store.
    pub fn with_object_store(mut self, object_store: Option<S3Store>) -> Self {
        self.object_store = object_store;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_prompts_inject_webhook_payloads() {
        let payload = serde_json::json!({"issue": 42});
        assert_eq!(
            task_webhook_prompt("Triage {{payload}}", &payload),
            "Triage {\n  \"issue\": 42\n}"
        );
        assert_eq!(
            task_webhook_prompt("Read {{data}}", &payload),
            "Read {\n  \"issue\": 42\n}"
        );
        assert!(
            task_webhook_prompt("Handle the event", &payload)
                .ends_with("Webhook payload:\n{\n  \"issue\": 42\n}")
        );
    }

    #[test]
    fn model_allowlist_handles_provider_prefixes_and_model_tags() {
        let allowed = vec![
            "openai:gpt-4o".to_owned(),
            "openai-compat:llama3.1:8b".to_owned(),
        ];
        assert!(model_is_allowed(&allowed, "gpt-4o"));
        assert!(model_is_allowed(&allowed, "llama3.1:8b"));
        assert!(!model_is_allowed(&allowed, "8b"));
        assert!(!model_is_allowed(&allowed, "gpt-4.1"));
        assert!(model_is_allowed(&[], "anything"));
    }

    #[test]
    fn run_model_follows_request_agent_project_workspace_then_deployment() {
        assert_eq!(
            select_run_model(
                Some("request".to_owned()),
                Some("agent".to_owned()),
                Some("project".to_owned()),
                Some("workspace".to_owned()),
                "deployment",
            ),
            "request"
        );
        assert_eq!(
            select_run_model(
                None,
                Some("agent".to_owned()),
                Some("project".to_owned()),
                Some("workspace".to_owned()),
                "deployment",
            ),
            "agent"
        );
        assert_eq!(
            select_run_model(
                None,
                None,
                Some("project".to_owned()),
                Some("workspace".to_owned()),
                "deployment",
            ),
            "project"
        );
        assert_eq!(
            select_run_model(None, None, None, Some("workspace".to_owned()), "deployment",),
            "workspace"
        );
        assert_eq!(
            select_run_model(None, None, None, None, "deployment"),
            "deployment"
        );
    }

    #[test]
    fn knowledge_scope_budget_only_comes_from_the_validated_request() {
        let base = serde_json::json!({
            "max_steps": 4,
            "knowledge_collection_ids": ["agent-budget-must-not-leak"]
        });
        let request = serde_json::json!({"reasoning_effort": "high"});
        assert_eq!(
            merge_run_budget(Some(base.clone()), Some(request)),
            Some(serde_json::json!({"max_steps": 4, "reasoning_effort": "high"}))
        );

        let request = serde_json::json!({
            "knowledge_collection_ids": ["validated-request-scope"]
        });
        assert_eq!(
            merge_run_budget(Some(base), Some(request)),
            Some(serde_json::json!({
                "max_steps": 4,
                "knowledge_collection_ids": ["validated-request-scope"]
            }))
        );
    }

    #[test]
    fn agent_action_secrets_are_sealed_preserved_and_cleared() {
        let cipher = Cipher::from_bytes(&[0x11; 32]).unwrap();
        let input = AgentActionInput {
            name: "lookup".to_owned(),
            description: "Lookup".to_owned(),
            method: "GET".to_owned(),
            url: "https://api.example.invalid/users".to_owned(),
            parameters: Vec::new(),
            request_body: None,
            request_body_required: false,
            auth_type: AgentActionAuthType::Bearer,
            auth_name: None,
            auth_location: None,
            auth_secret: Some("placeholder-secret".to_owned()),
            clear_auth_secret: false,
            oauth_authorization_url: None,
            oauth_token_url: None,
            oauth_client_id: None,
            oauth_client_secret: None,
            oauth_scopes: Vec::new(),
            oauth_token_exchange_method: None,
            clear_oauth_client_secret: false,
        };
        let sealed = seal_agent_actions(Some(&cipher), vec![input], &serde_json::json!([]))
            .expect("seal action");
        let stored = StoredAgentAction::parse_list(&sealed);
        assert_eq!(stored.len(), 1);
        assert!(stored[0].has_secret());
        assert_ne!(
            stored[0].secret_ciphertext.as_deref(),
            Some("placeholder-secret")
        );
        let ciphertext = URL_SAFE_NO_PAD
            .decode(stored[0].secret_ciphertext.as_deref().unwrap())
            .unwrap();
        let nonce = URL_SAFE_NO_PAD
            .decode(stored[0].secret_nonce.as_deref().unwrap())
            .unwrap();
        assert_eq!(
            cipher.decrypt(&ciphertext, &nonce).unwrap(),
            b"placeholder-secret"
        );

        let preserved = seal_agent_actions(
            Some(&cipher),
            vec![AgentActionInput {
                auth_secret: None,
                ..AgentActionInput {
                    name: "lookup".to_owned(),
                    description: "Lookup".to_owned(),
                    method: "GET".to_owned(),
                    url: "https://api.example.invalid/users".to_owned(),
                    parameters: Vec::new(),
                    request_body: None,
                    request_body_required: false,
                    auth_type: AgentActionAuthType::Bearer,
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
                }
            }],
            &sealed,
        )
        .unwrap();
        assert_eq!(
            StoredAgentAction::parse_list(&preserved)[0]
                .secret_ciphertext
                .as_deref(),
            stored[0].secret_ciphertext.as_deref()
        );

        let cleared = seal_agent_actions(
            Some(&cipher),
            vec![AgentActionInput {
                name: "lookup".to_owned(),
                description: "Lookup".to_owned(),
                method: "GET".to_owned(),
                url: "https://api.example.invalid/users".to_owned(),
                parameters: Vec::new(),
                request_body: None,
                request_body_required: false,
                auth_type: AgentActionAuthType::None,
                auth_name: None,
                auth_location: None,
                auth_secret: None,
                clear_auth_secret: true,
                oauth_authorization_url: None,
                oauth_token_url: None,
                oauth_client_id: None,
                oauth_client_secret: None,
                oauth_scopes: Vec::new(),
                oauth_token_exchange_method: None,
                clear_oauth_client_secret: false,
            }],
            &preserved,
        )
        .unwrap();
        assert!(!StoredAgentAction::parse_list(&cleared)[0].has_secret());
    }

    #[test]
    fn agent_action_oauth_client_secrets_are_sealed_preserved_and_cleared() {
        let cipher = Cipher::from_bytes(&[0x33; 32]).unwrap();
        let input = AgentActionInput {
            name: "lookup".to_owned(),
            description: "Lookup".to_owned(),
            method: "GET".to_owned(),
            url: "https://api.example.invalid/users".to_owned(),
            parameters: Vec::new(),
            request_body: None,
            request_body_required: false,
            auth_type: AgentActionAuthType::OAuth,
            auth_name: None,
            auth_location: None,
            auth_secret: None,
            clear_auth_secret: true,
            oauth_authorization_url: Some("https://auth.example.invalid/authorize".to_owned()),
            oauth_token_url: Some("https://auth.example.invalid/token".to_owned()),
            oauth_client_id: Some("client-1".to_owned()),
            oauth_client_secret: Some("oauth-client-secret".to_owned()),
            oauth_scopes: vec!["read".to_owned()],
            oauth_token_exchange_method: Some("basic".to_owned()),
            clear_oauth_client_secret: false,
        };
        let sealed = seal_agent_actions(Some(&cipher), vec![input], &serde_json::json!([]))
            .expect("seal OAuth action");
        let stored = StoredAgentAction::parse_list(&sealed);
        assert!(stored[0].has_oauth_client_secret());
        assert_ne!(
            stored[0].oauth_client_secret_ciphertext.as_deref(),
            Some("oauth-client-secret")
        );
        let ciphertext = URL_SAFE_NO_PAD
            .decode(stored[0].oauth_client_secret_ciphertext.as_deref().unwrap())
            .unwrap();
        let nonce = URL_SAFE_NO_PAD
            .decode(stored[0].oauth_client_secret_nonce.as_deref().unwrap())
            .unwrap();
        assert_eq!(
            cipher.decrypt(&ciphertext, &nonce).unwrap(),
            b"oauth-client-secret"
        );

        let preserved = seal_agent_actions(
            Some(&cipher),
            vec![AgentActionInput {
                name: "lookup".to_owned(),
                description: "Lookup".to_owned(),
                method: "GET".to_owned(),
                url: "https://api.example.invalid/users".to_owned(),
                parameters: Vec::new(),
                request_body: None,
                request_body_required: false,
                auth_type: AgentActionAuthType::OAuth,
                auth_name: None,
                auth_location: None,
                auth_secret: None,
                clear_auth_secret: true,
                oauth_authorization_url: Some("https://auth.example.invalid/authorize".to_owned()),
                oauth_token_url: Some("https://auth.example.invalid/token".to_owned()),
                oauth_client_id: Some("client-1".to_owned()),
                oauth_client_secret: None,
                oauth_scopes: vec!["read".to_owned()],
                oauth_token_exchange_method: Some("basic".to_owned()),
                clear_oauth_client_secret: false,
            }],
            &sealed,
        )
        .unwrap();
        assert_eq!(
            StoredAgentAction::parse_list(&preserved)[0]
                .oauth_client_secret_ciphertext
                .as_deref(),
            stored[0].oauth_client_secret_ciphertext.as_deref()
        );

        let cleared = seal_agent_actions(
            Some(&cipher),
            vec![AgentActionInput {
                name: "lookup".to_owned(),
                description: "Lookup".to_owned(),
                method: "GET".to_owned(),
                url: "https://api.example.invalid/users".to_owned(),
                parameters: Vec::new(),
                request_body: None,
                request_body_required: false,
                auth_type: AgentActionAuthType::OAuth,
                auth_name: None,
                auth_location: None,
                auth_secret: None,
                clear_auth_secret: true,
                oauth_authorization_url: Some("https://auth.example.invalid/authorize".to_owned()),
                oauth_token_url: Some("https://auth.example.invalid/token".to_owned()),
                oauth_client_id: Some("client-1".to_owned()),
                oauth_client_secret: None,
                oauth_scopes: vec!["read".to_owned()],
                oauth_token_exchange_method: Some("basic".to_owned()),
                clear_oauth_client_secret: true,
            }],
            &preserved,
        )
        .unwrap();
        assert!(!StoredAgentAction::parse_list(&cleared)[0].has_oauth_client_secret());
    }
}
